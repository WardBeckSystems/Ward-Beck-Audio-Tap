// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lighting desk: floors of four channels, the scenes, the cue stack and the master, with no I/O.
//!
//! Why a separate file: the state machine is tested on its own, at any time `t` (seconds); lib.rs owns the clock,
//! the file and the sender.
//!
//! - A floor (STUDIO A, STUDIO B …: SPOG's Destinations / Floor tree) has four channels: KEY, FILL, BACK, SET. Each
//!   channel has a fader (0 … 1) and a colour temperature (0 … 1 = 3200 … 5600 K).
//! - A scene is a level for each of the four channels (SPOG's NEWS, INTERVIEW, WIDE, DRAMATIC, PROMO, BLACKOUT; SET is
//!   SPOG's background). A scene goes to every floor.
//! - The cue stack is the scenes in order. ARMED is the next cue (the SCENE ring shows it). GO fades from what is
//!   live to ARMED in the fade time, then ARMED moves on one. BACK fades to the cue before the live one.
//! - A fader moved during a fade stops the fade on that channel (the hand wins).
//! - MASTER scales every output.

use serde_json::{json, Value};

/// The channels of a floor.
pub const CHANNELS: [&str; 4] = ["KEY", "FILL", "BACK", "SET"];
/// The most floors.
pub const MAX_FLOORS: usize = 8;

/// One scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub name: String,
    pub levels: [f64; 4],
}

/// The default scenes (SPOG lighting/state.ts, SET = its BG).
pub fn default_scenes() -> Vec<Scene> {
    [
        ("NEWS", [0.85, 0.45, 0.7, 0.6]),
        ("INTERVIEW", [0.7, 0.6, 0.6, 0.5]),
        ("WIDE", [0.9, 0.7, 0.8, 0.8]),
        ("DRAMATIC", [0.95, 0.2, 0.8, 0.3]),
        ("PROMO", [0.6, 0.5, 0.6, 0.7]),
        ("BLACKOUT", [0.0, 0.0, 0.0, 0.0]),
    ]
    .iter()
    .map(|(n, l)| Scene { name: n.to_string(), levels: *l })
    .collect()
}

/// One channel: its fader, its colour temperature and its fade (from, to, start, length).
#[derive(Clone, Debug, PartialEq)]
pub struct Chan {
    pub level: f64,
    pub cct: f64,
    fade: Option<(f64, f64, f64, f64)>,
}

impl Chan {
    fn new(level: f64) -> Chan {
        Chan { level, cct: 0.5, fade: None }
    }
    /// The level at time `t` (the fade's level while it runs); a finished fade lands.
    pub fn at(&mut self, t: f64) -> f64 {
        if let Some((a, b, t0, len)) = self.fade {
            let k = if len <= 0.0 { 1.0 } else { ((t - t0) / len).clamp(0.0, 1.0) };
            self.level = if k >= 1.0 { b } else { a + (b - a) * k };
            if k >= 1.0 {
                self.fade = None;
            }
        }
        self.level
    }
    /// True while it fades.
    pub fn fading(&self) -> bool {
        self.fade.is_some()
    }
}

/// One floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Floor {
    pub name: String,
    pub ch: [Chan; 4],
}

/// The desk.
#[derive(Clone, Debug, PartialEq)]
pub struct Desk {
    pub floors: Vec<Floor>,
    pub scenes: Vec<Scene>,
    /// the cue that is live (None: no cue yet, the faders by hand)
    pub live: Option<usize>,
    /// the next cue (GO goes there)
    pub armed: usize,
    /// the fade time of GO / BACK, seconds
    pub fade_s: f64,
    /// the master, 0 … 1
    pub master: f64,
}

impl Default for Desk {
    fn default() -> Self {
        Desk::new(&["STUDIO A", "STUDIO B"])
    }
}

impl Desk {
    /// A desk with these floors, the default scenes, all channels at NEWS (SPOG's start), armed on INTERVIEW.
    pub fn new(floors: &[&str]) -> Desk {
        let scenes = default_scenes();
        let l = scenes[0].levels;
        Desk {
            floors: floors.iter().take(MAX_FLOORS).map(|n| Floor { name: n.to_string(), ch: l.map(Chan::new) }).collect(),
            scenes,
            live: Some(0),
            armed: 1,
            fade_s: 3.0,
            master: 1.0,
        }
    }

    /// Fades every floor to scene `i` from time `t`, makes it live, and arms the one after.
    pub fn goto(&mut self, i: usize, t: f64) {
        let Some(sc) = self.scenes.get(i).cloned() else { return };
        for f in &mut self.floors {
            for (c, to) in f.ch.iter_mut().zip(sc.levels) {
                let from = c.at(t);
                c.fade = Some((from, to, t, self.fade_s));
            }
        }
        self.live = Some(i);
        self.armed = (i + 1) % self.scenes.len();
    }

    /// CUE GO: to the armed cue.
    pub fn go(&mut self, t: f64) {
        self.goto(self.armed, t);
    }

    /// CUE BACK: to the cue before the live one (the last after the first).
    pub fn back(&mut self, t: f64) {
        let n = self.scenes.len();
        let to = match self.live {
            Some(l) => (l + n - 1) % n,
            None => self.armed,
        };
        self.goto(to, t);
    }

    /// Moves a fader by hand: it stops that channel's fade.
    pub fn set(&mut self, floor: usize, ch: usize, level: f64) -> Result<(), String> {
        let c = self.floors.get_mut(floor).and_then(|f| f.ch.get_mut(ch)).ok_or("no such floor or channel")?;
        c.fade = None;
        c.level = level.clamp(0.0, 1.0);
        Ok(())
    }

    /// Stores the levels of floor `floor` (now) into scene `i`, or as a new scene `name` when `i` is past the end.
    pub fn store(&mut self, floor: usize, i: usize, name: Option<&str>, t: f64) -> Result<(), String> {
        let f = self.floors.get_mut(floor).ok_or("no such floor")?;
        let levels = [0, 1, 2, 3].map(|k| f.ch[k].at(t));
        if i < self.scenes.len() {
            self.scenes[i].levels = levels;
            if let Some(n) = name {
                self.scenes[i].name = n.to_uppercase();
            }
        } else {
            self.scenes.push(Scene { name: name.unwrap_or("SCENE").to_uppercase(), levels });
        }
        Ok(())
    }

    /// Gives the outputs (level × master) of every floor at time `t`, 0 … 1.
    pub fn outputs(&mut self, t: f64) -> Vec<[f64; 4]> {
        let m = self.master;
        self.floors.iter_mut().map(|f| [0, 1, 2, 3].map(|k| f.ch[k].at(t) * m)).collect()
    }

    /// True while any channel fades.
    pub fn fading(&self) -> bool {
        self.floors.iter().any(|f| f.ch.iter().any(Chan::fading))
    }

    /// Gives the desk as JSON at time `t` (GET and the file).
    pub fn json(&mut self, t: f64) -> Value {
        let m = self.master;
        let fading = self.fading();
        json!({
            "floors": self.floors.iter_mut().map(|f| json!({
                "name": f.name,
                "channels": f.ch.iter_mut().enumerate().map(|(k, c)| {
                    let l = c.at(t);
                    json!({"name": CHANNELS[k], "level": round(l), "cct": round(c.cct), "kelvin": kelvin(c.cct), "out": round(l * m)})
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "scenes": self.scenes.iter().map(|s| json!({"name": s.name, "levels": s.levels})).collect::<Vec<_>>(),
            "live": self.live, "armed": self.armed, "armed_name": self.scenes.get(self.armed).map(|s| s.name.clone()),
            "live_name": self.live.and_then(|l| self.scenes.get(l)).map(|s| s.name.clone()),
            "fade_s": self.fade_s, "master": round(self.master), "fading": fading,
        })
    }
}

/// Rounds to 0.001 (so a parameter does not change for a float's last digit).
fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Gives the colour temperature in Kelvin of 0 … 1 (SPOG's tempK: 3200 … 5600 K).
pub fn kelvin(t: f64) -> u32 {
    (3200.0 + t.clamp(0.0, 1.0) * 2400.0).round() as u32
}

/// Gives an 8-bit DMX value of 0 … 1.
pub fn dmx(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GO fades from NEWS to INTERVIEW over 3 s (half way at 1.5 s), then arms WIDE; BACK goes back to NEWS.
    #[test]
    fn go_fades_and_back_returns() {
        let mut d = Desk::default();
        d.go(10.0);
        assert_eq!((d.live, d.armed), (Some(1), 2));
        let mid = d.outputs(11.5)[0][0];
        assert!((mid - 0.775).abs() < 1e-9, "KEY half way 0.85 → 0.7: {mid}");
        assert!(d.fading());
        assert_eq!(d.outputs(13.0)[1], [0.7, 0.6, 0.6, 0.5]);
        assert!(!d.fading());
        d.back(20.0);
        assert_eq!(d.live, Some(0));
        assert_eq!(d.outputs(30.0)[0], [0.85, 0.45, 0.7, 0.6]);
    }

    /// The master scales; a fader by hand stops its fade; STORE keeps a floor's levels as a scene.
    #[test]
    fn master_hand_and_store() {
        let mut d = Desk { master: 0.5, ..Default::default() };
        assert_eq!(d.outputs(0.0)[0][0], 0.425);
        d.go(0.0);
        d.set(0, 1, 0.1).unwrap();
        assert_eq!(d.outputs(1.0)[0][1], 0.05, "the hand wins");
        d.store(0, 99, Some("mine"), 5.0).unwrap();
        assert_eq!(d.scenes.last().unwrap().name, "MINE");
        assert!(d.set(5, 0, 1.0).is_err());
        assert_eq!(dmx(1.0), 255);
        assert_eq!(kelvin(0.5), 4400);
    }
}
