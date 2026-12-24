// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shading state of the CCU (Camera Control Unit): eight cameras, each with its paint, its links and four scenes; two RCPs (A, B), each
//! painting the camera it has picked.
//!
//! Why a separate file: the state and its limits are one job, apart from the API (Application Programming Interface) (lib.rs) and from the way a value
//! reaches a camera (route.rs). The controls are SPOG (Like.audio SPOG) camera-control's shading (iris, master black, master gain, gamma,
//! shutter, R G B gain, R G B black) and the CCU FUNCTIONS of XTM (Ward-Beck XTM console) issue #194 (bars, saturation, gamut clip, scenes).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The cameras a CCU paints. Why: SPOG's camera bank has eight; each RCP (Remote Control Panel) picks one of them.
pub const CAMS: usize = 8;
/// The RCPs (remote control panels) of the bucket. Why: two RCP sets fill the ten-wide bucket (2 × 5 units).
pub const RCPS: [&str; 2] = ["A", "B"];
/// The scenes a camera stores. Why: SCENE 1-4 store / recall (issue #194).
pub const SCENES: usize = 4;

/// One number control: its key in the API, its label on the face, its range, its default, its unit.
///
/// Why: the parameters (IS-12), the POST check and the face's knobs all read this one table.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    pub key: &'static str,
    pub label: &'static str,
    pub minimum: f64,
    pub maximum: f64,
    pub default: f64,
    pub unit: &'static str,
    pub step: f64,
}

/// The number controls. Why: one table; `Paint::get` / `set` name the same keys.
pub const CONTROLS: &[Control] = &[
    Control { key: "iris", label: "IRIS", minimum: 0.0, maximum: 100.0, default: 56.0, unit: "%", step: 1.0 },
    Control { key: "m_black", label: "M.BLACK", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "m_gain", label: "M.GAIN", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "gamma", label: "GAMMA", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "", step: 1.0 },
    Control { key: "shutter_hz", label: "SHUTTER", minimum: 50.0, maximum: 1000.0, default: 50.0, unit: "Hz", step: 1.0 },
    Control { key: "r_gain", label: "R GAIN", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "g_gain", label: "G GAIN", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "b_gain", label: "B GAIN", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "r_black", label: "R BLACK", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "g_black", label: "G BLACK", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "b_black", label: "B BLACK", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "saturation", label: "SATURATION", minimum: 0.0, maximum: 200.0, default: 100.0, unit: "%", step: 1.0 },
];
/// The switch controls. Why: BARS and GAMUT CLIP are latching keys.
pub const SWITCHES: &[(&str, &str)] = &[("bars", "BARS"), ("gamut_clip", "GAMUT CLIP")];

/// Gives the number control `key`. Why: the POST check clamps by it.
pub fn control(key: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|control| control.key == key)
}

/// The paint of one camera: every shading value. Why: a scene stores a whole Paint; the routes read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Paint {
    pub iris: f64,
    #[serde(rename = "m_black")]
    pub master_black: f64,
    #[serde(rename = "m_gain")]
    pub master_gain: f64,
    pub gamma: f64,
    #[serde(rename = "shutter_hz")]
    pub shutter_hertz: f64,
    #[serde(rename = "r_gain")]
    pub red_gain: f64,
    #[serde(rename = "g_gain")]
    pub green_gain: f64,
    #[serde(rename = "b_gain")]
    pub blue_gain: f64,
    #[serde(rename = "r_black")]
    pub red_black: f64,
    #[serde(rename = "g_black")]
    pub green_black: f64,
    #[serde(rename = "b_black")]
    pub blue_black: f64,
    pub saturation: f64,
    pub bars: bool,
    pub gamut_clip: bool,
}

impl Default for Paint {
    fn default() -> Self {
        let default_of = |key: &str| control(key).map(|control| control.default).unwrap_or(0.0);
        Paint {
            iris: default_of("iris"), master_black: 0.0, master_gain: 0.0, gamma: 0.0, shutter_hertz: default_of("shutter_hz"),
            red_gain: 0.0, green_gain: 0.0, blue_gain: 0.0, red_black: 0.0, green_black: 0.0, blue_black: 0.0,
            saturation: default_of("saturation"), bars: false, gamut_clip: false,
        }
    }
}

impl Paint {
    /// Gives the number `key`. Why: the routes and the tests read a control by its key.
    pub fn get(&self, key: &str) -> Option<f64> {
        Some(match key {
            "iris" => self.iris,
            "m_black" => self.master_black,
            "m_gain" => self.master_gain,
            "gamma" => self.gamma,
            "shutter_hz" => self.shutter_hertz,
            "r_gain" => self.red_gain,
            "g_gain" => self.green_gain,
            "b_gain" => self.blue_gain,
            "r_black" => self.red_black,
            "g_black" => self.green_black,
            "b_black" => self.blue_black,
            "saturation" => self.saturation,
            _ => return None,
        })
    }
    /// Sets the number `key` to `value`, clamped to its range. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, value: f64) -> bool {
        let Some(control) = control(key) else { return false };
        let value = if value.is_finite() { value.clamp(control.minimum, control.maximum) } else { control.default };
        let slot = match key {
            "iris" => &mut self.iris,
            "m_black" => &mut self.master_black,
            "m_gain" => &mut self.master_gain,
            "gamma" => &mut self.gamma,
            "shutter_hz" => &mut self.shutter_hertz,
            "r_gain" => &mut self.red_gain,
            "g_gain" => &mut self.green_gain,
            "b_gain" => &mut self.blue_gain,
            "r_black" => &mut self.red_black,
            "g_black" => &mut self.green_black,
            "b_black" => &mut self.blue_black,
            "saturation" => &mut self.saturation,
            _ => return false,
        };
        *slot = value;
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
    pub fn set_switch(&mut self, key: &str, value: bool) -> bool {
        match key {
            "bars" => self.bars = value,
            "gamut_clip" => self.gamut_clip = value,
            _ => return false,
        }
        true
    }
}

/// Where a camera's paint goes: its VISCA (Video System Control Architecture) address and / or its colour-corrector channel.
///
/// Why: issue #194: "camera paint over its own protocol where it has one; else applied on the flow by
/// mxl-color-corrector". Empty = not linked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Link {
    /// `host:port` of the camera's VISCA: port 52381 = VISCA over IP (Internet Protocol) (Sony framing), any other port = raw VISCA on UDP (User Datagram Protocol).
    pub visca: String,
    /// the camera's model (head.rs): "" or `standard`, `sony-brc-x400`, `sony-brc-x1000`, `sony-ilme-fr7`
    pub model: String,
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
            .map(|index| Cam { link: Link { cc_channel: (index as u32) + 1, ..Link::default() }, ..Cam::default() })
            .collect();
        Ccu { cams, rcp: vec![1, 2] }
    }
}

impl Ccu {
    /// Makes a loaded state whole: eight cameras, four scenes each, two RCPs on cameras 1-8.
    /// Why: an old or hand-edited ccu.json must not panic an index.
    pub fn mend(&mut self) {
        self.cams.resize_with(CAMS, Cam::default);
        for (index, camera) in self.cams.iter_mut().enumerate() {
            camera.scenes.resize(SCENES, None);
            if camera.link.cc_channel == 0 {
                camera.link.cc_channel = index as u32 + 1;
            }
            camera.name = clean_name(&camera.name);
            let previous_paint = camera.paint.clone();
            for control in CONTROLS {
                camera.paint.set(control.key, previous_paint.get(control.key).unwrap_or(control.default));
            }
        }
        self.rcp.resize(RCPS.len(), 1);
        for camera_of_panel in self.rcp.iter_mut() {
            *camera_of_panel = (*camera_of_panel).clamp(1, CAMS as u32);
        }
    }
}

/// Gives a user label as the yellow screen shows it: capitals, 8 characters. Why: the label is 8 characters everywhere.
pub fn clean_name(typed: &str) -> String {
    typed.trim().to_uppercase().chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every control of the table can be read and set, and a set is clamped.
    #[test]
    fn every_control_reads_and_clamps() {
        let mut paint = Paint::default();
        for control in CONTROLS {
            assert_eq!(paint.get(control.key), Some(control.default), "{}", control.key);
            assert!(paint.set(control.key, control.maximum + 1000.0));
            assert_eq!(paint.get(control.key), Some(control.maximum));
        }
        assert!(!paint.set("nope", 1.0));
    }

    /// A state with too few cameras or scenes is made whole.
    #[test]
    fn mend_fills_the_state() {
        let mut state = Ccu { cams: vec![Cam { scenes: vec![], ..Cam::default() }], rcp: vec![99] };
        state.mend();
        assert_eq!(state.cams.len(), CAMS);
        assert_eq!(state.cams[0].scenes.len(), SCENES);
        assert_eq!(state.rcp, vec![8, 1]);
        assert_eq!(state.cams[0].link.cc_channel, 1);
    }
}
