// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shading state of the CCU: eight cameras, each with its paint, its links and four scenes; two RCPs (A, B), each
//! painting the camera it has picked.
//!
//! Why a separate file: the state and its limits are one job, apart from the API (lib.rs) and from the way a value
//! reaches a camera (route.rs). The controls are SPOG camera-control's shading (iris, master black, master gain, gamma,
//! shutter, R G B gain, R G B black) and the CCU FUNCTIONS of XTM issue #194 (bars, saturation, gamut clip, scenes).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The cameras a CCU paints. Why: SPOG's camera bank has eight; each RCP picks one of them.
pub const CAMS: usize = 8;
/// The RCPs (remote control panels) of the bucket. Why: two RCP sets fill the ten-wide bucket (2 × 5 units).
pub const RCPS: [&str; 2] = ["A", "B"];
/// The scenes a camera stores. Why: SCENE 1-4 store / recall (issue #194).
pub const SCENES: usize = 4;

/// One number control: its key in the API, its label on the face, its range, its default, its unit.
///
/// Why: the parameters (IS-12), the POST check and the face's knobs all read this one table.
#[derive(Clone, Copy, Debug)]
pub struct Ctl {
    pub key: &'static str,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub unit: &'static str,
    pub step: f64,
}

/// The number controls. Why: one table; `Paint::get` / `set` name the same keys.
pub const CONTROLS: &[Ctl] = &[
    Ctl { key: "iris", label: "IRIS", min: 0.0, max: 100.0, default: 56.0, unit: "%", step: 1.0 },
    Ctl { key: "m_black", label: "M.BLACK", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "m_gain", label: "M.GAIN", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "gamma", label: "GAMMA", min: -100.0, max: 100.0, default: 0.0, unit: "", step: 1.0 },
    Ctl { key: "shutter_hz", label: "SHUTTER", min: 50.0, max: 1000.0, default: 50.0, unit: "Hz", step: 1.0 },
    Ctl { key: "r_gain", label: "R GAIN", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "g_gain", label: "G GAIN", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "b_gain", label: "B GAIN", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "r_black", label: "R BLACK", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "g_black", label: "G BLACK", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "b_black", label: "B BLACK", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "saturation", label: "SATURATION", min: 0.0, max: 200.0, default: 100.0, unit: "%", step: 1.0 },
];
/// The switch controls. Why: BARS and GAMUT CLIP are latching keys.
pub const SWITCHES: &[(&str, &str)] = &[("bars", "BARS"), ("gamut_clip", "GAMUT CLIP")];

/// Gives the number control `key`. Why: the POST check clamps by it.
pub fn ctl(key: &str) -> Option<&'static Ctl> {
    CONTROLS.iter().find(|c| c.key == key)
}

/// The paint of one camera: every shading value. Why: a scene stores a whole Paint; the routes read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Paint {
    pub iris: f64,
    pub m_black: f64,
    pub m_gain: f64,
    pub gamma: f64,
    pub shutter_hz: f64,
    pub r_gain: f64,
    pub g_gain: f64,
    pub b_gain: f64,
    pub r_black: f64,
    pub g_black: f64,
    pub b_black: f64,
    pub saturation: f64,
    pub bars: bool,
    pub gamut_clip: bool,
}

impl Default for Paint {
    fn default() -> Self {
        let d = |k: &str| ctl(k).map(|c| c.default).unwrap_or(0.0);
        Paint {
            iris: d("iris"), m_black: 0.0, m_gain: 0.0, gamma: 0.0, shutter_hz: d("shutter_hz"),
            r_gain: 0.0, g_gain: 0.0, b_gain: 0.0, r_black: 0.0, g_black: 0.0, b_black: 0.0,
            saturation: d("saturation"), bars: false, gamut_clip: false,
        }
    }
}

impl Paint {
    /// Gives the number `key`. Why: the routes and the tests read a control by its key.
    pub fn get(&self, key: &str) -> Option<f64> {
        Some(match key {
            "iris" => self.iris,
            "m_black" => self.m_black,
            "m_gain" => self.m_gain,
            "gamma" => self.gamma,
            "shutter_hz" => self.shutter_hz,
            "r_gain" => self.r_gain,
            "g_gain" => self.g_gain,
            "b_gain" => self.b_gain,
            "r_black" => self.r_black,
            "g_black" => self.g_black,
            "b_black" => self.b_black,
            "saturation" => self.saturation,
            _ => return None,
        })
    }
    /// Sets the number `key` to `v`, clamped to its range. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let Some(c) = ctl(key) else { return false };
        let v = if v.is_finite() { v.clamp(c.min, c.max) } else { c.default };
        let slot = match key {
            "iris" => &mut self.iris,
            "m_black" => &mut self.m_black,
            "m_gain" => &mut self.m_gain,
            "gamma" => &mut self.gamma,
            "shutter_hz" => &mut self.shutter_hz,
            "r_gain" => &mut self.r_gain,
            "g_gain" => &mut self.g_gain,
            "b_gain" => &mut self.b_gain,
            "r_black" => &mut self.r_black,
            "g_black" => &mut self.g_black,
            "b_black" => &mut self.b_black,
            "saturation" => &mut self.saturation,
            _ => return false,
        };
        *slot = v;
        true
    }
    /// Gives the switch `key`. Why: as `get`, for BARS and GAMUT CLIP.
    pub fn switch(&self, key: &str) -> Option<bool> {
        match key {
            "bars" => Some(self.bars),
            "gamut_clip" => Some(self.gamut_clip),
            _ => None,
        }
    }
    /// Sets the switch `key`. Gives false for an unknown key.
    pub fn set_switch(&mut self, key: &str, v: bool) -> bool {
        match key {
            "bars" => self.bars = v,
            "gamut_clip" => self.gamut_clip = v,
            _ => return false,
        }
        true
    }
}

/// Where a camera's paint goes: its VISCA address and / or its colour-corrector channel.
///
/// Why: issue #194: "camera paint over its own protocol where it has one; else applied on the flow by
/// mxl-color-corrector". Empty = not linked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Link {
    /// `host:port` of the camera's VISCA: port 52381 = VISCA over IP (Sony framing), any other port = raw VISCA on UDP.
    pub visca: String,
    /// the base address of the mxl-color-corrector on this camera's flow (`http://127.0.0.1:8140`)
    pub cc: String,
    /// the corrector's channel that reads this camera's flow (1-16)
    pub cc_channel: u32,
}

/// One camera. Why: the RCPs paint it; the scenes and the links belong to it, not to the RCP.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Cam {
    /// the yellow user label (8 characters)
    pub name: String,
    pub paint: Paint,
    pub link: Link,
    /// SCENE 1-4: a stored paint, or none
    pub scenes: Vec<Option<Paint>>,
}

impl Default for Cam {
    fn default() -> Self {
        Cam { name: String::new(), paint: Paint::default(), link: Link::default(), scenes: vec![None; SCENES] }
    }
}

/// The whole CCU: the cameras and which camera each RCP paints. Why: one state, saved in ccu.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Ccu {
    pub cams: Vec<Cam>,
    /// the camera (1-8) of RCP A and RCP B
    pub rcp: Vec<u32>,
}

impl Default for Ccu {
    fn default() -> Self {
        let cams = (0..CAMS)
            .map(|i| Cam { link: Link { cc_channel: (i as u32) + 1, ..Link::default() }, ..Cam::default() })
            .collect();
        Ccu { cams, rcp: vec![1, 2] }
    }
}

impl Ccu {
    /// Makes a loaded state whole: eight cameras, four scenes each, two RCPs on cameras 1-8.
    /// Why: an old or hand-edited ccu.json must not panic an index.
    pub fn mend(&mut self) {
        self.cams.resize_with(CAMS, Cam::default);
        for (i, c) in self.cams.iter_mut().enumerate() {
            c.scenes.resize(SCENES, None);
            if c.link.cc_channel == 0 {
                c.link.cc_channel = i as u32 + 1;
            }
            c.name = clean_name(&c.name);
            let p = c.paint.clone();
            for k in CONTROLS {
                c.paint.set(k.key, p.get(k.key).unwrap_or(k.default));
            }
        }
        self.rcp.resize(RCPS.len(), 1);
        for r in self.rcp.iter_mut() {
            *r = (*r).clamp(1, CAMS as u32);
        }
    }
}

/// Gives a user label as the yellow screen shows it: capitals, 8 characters. Why: the label is 8 characters everywhere.
pub fn clean_name(s: &str) -> String {
    s.trim().to_uppercase().chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every control of the table can be read and set, and a set is clamped.
    #[test]
    fn every_control_reads_and_clamps() {
        let mut p = Paint::default();
        for c in CONTROLS {
            assert_eq!(p.get(c.key), Some(c.default), "{}", c.key);
            assert!(p.set(c.key, c.max + 1000.0));
            assert_eq!(p.get(c.key), Some(c.max));
        }
        assert!(!p.set("nope", 1.0));
    }

    /// A state with too few cameras or scenes is made whole.
    #[test]
    fn mend_fills_the_state() {
        let mut c = Ccu { cams: vec![Cam { scenes: vec![], ..Cam::default() }], rcp: vec![99] };
        c.mend();
        assert_eq!(c.cams.len(), CAMS);
        assert_eq!(c.cams[0].scenes.len(), SCENES);
        assert_eq!(c.rcp, vec![8, 1]);
        assert_eq!(c.cams[0].link.cc_channel, 1);
    }
}
