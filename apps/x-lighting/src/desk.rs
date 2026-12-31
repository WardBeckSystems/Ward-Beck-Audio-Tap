// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lighting desk: floors of four channels, the scenes, the cue stack and the master, with no I/O.
//!
//! Why a separate file: the state machine is tested on its own, at any time `time` (seconds); lib.rs owns the clock,
//! the file and the sender.
//!
//! - A floor (STUDIO A, STUDIO B …: SPOG's (Like.audio's console) Destinations / Floor tree) has four channels: KEY, FILL, BACK, SET. Each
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
pub const MAXIMUM_FLOORS: usize = 8;
/// The fixtures of one zone: a zone is KEY, FILL, BACK or SET of a floor (user, 2026-12-24: "break out 24 faders perzone").
pub const FIXTURES: usize = 24;
/// The most scenes, and the most characters of a scene's name. Why: all of them are in each status and in the file.
const MOST_SCENES: usize = 256;
const LONGEST_NAME: usize = 64;
/// How long a bump holds after the last request of it, seconds. Why: the page renews it while the key is held, so a page
/// that closes leaves no light at full.
pub const BUMP_SECONDS: f64 = 1.5;

/// One scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub name: String,
    pub levels: [f64; 4],
}

/// The default scenes (SPOG lighting/state.ts, SET = its background).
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
    .map(|(name, levels)| Scene { name: name.to_string(), levels: *levels })
    .collect()
}

/// One channel: its fader, its colour temperature and its fade (from, to, start, length).
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub level: f64,
    pub colour_temperature: f64,
    /// each fixture's own fader, 0 … 1, under the zone's
    pub fixtures: [f64; FIXTURES],
    /// the times until which the zone, and each fixture, is bumped to full (not saved)
    pub bumped_until: f64,
    pub fixtures_bumped_until: [f64; FIXTURES],
    fade: Option<(f64, f64, f64, f64)>,
}

impl Channel {
    fn new(level: f64) -> Channel {
        Channel { level, colour_temperature: 0.5, fixtures: [1.0; FIXTURES], bumped_until: 0.0, fixtures_bumped_until: [0.0; FIXTURES], fade: None }
    }
    /// The level at time `time` (the fade's level while it runs); a finished fade lands.
    pub fn at(&mut self, time: f64) -> f64 {
        if let Some((from_level, to_level, started, length)) = self.fade {
            let progress = if length <= 0.0 { 1.0 } else { ((time - started) / length).clamp(0.0, 1.0) };
            self.level = if progress >= 1.0 { to_level } else { from_level + (to_level - from_level) * progress };
            if progress >= 1.0 {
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
    pub channels: [Channel; 4],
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
    pub fade_seconds: f64,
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
        let levels = scenes[0].levels;
        Desk {
            floors: floors.iter().take(MAXIMUM_FLOORS).map(|name| Floor { name: name.to_string(), channels: levels.map(Channel::new) }).collect(),
            scenes,
            live: Some(0),
            armed: 1,
            fade_seconds: 3.0,
            master: 1.0,
        }
    }

    /// Fades every floor to scene `scene_index` from time `time`, makes it live, and arms the one after.
    pub fn goto(&mut self, scene_index: usize, time: f64) {
        let Some(scene) = self.scenes.get(scene_index).cloned() else { return };
        for floor in &mut self.floors {
            for (channel, to) in floor.channels.iter_mut().zip(scene.levels) {
                let from = channel.at(time);
                channel.fade = Some((from, to, time, self.fade_seconds));
            }
        }
        self.live = Some(scene_index);
        self.armed = (scene_index + 1) % self.scenes.len();
    }

    /// CUE GO: to the armed cue.
    pub fn go(&mut self, time: f64) {
        self.goto(self.armed, time);
    }

    /// CUE BACK: to the cue before the live one (the last after the first).
    pub fn back(&mut self, time: f64) {
        let count = self.scenes.len();
        let to = match self.live {
            Some(live) => (live + count - 1) % count,
            None => self.armed,
        };
        self.goto(to, time);
    }

    /// Moves a fader by hand: it stops that channel's fade.
    pub fn set(&mut self, floor: usize, channel_index: usize, level: f64) -> Result<(), String> {
        let channel = self.floors.get_mut(floor).and_then(|floor_entry| floor_entry.channels.get_mut(channel_index)).ok_or("no such floor or channel")?;
        channel.fade = None;
        channel.level = level.clamp(0.0, 1.0);
        Ok(())
    }

    /// Moves one fixture's fader. It keeps the zone's level and any fade of it.
    pub fn set_fixture(&mut self, floor: usize, channel_index: usize, fixture: usize, level: f64) -> Result<(), String> {
        let channel = self.floors.get_mut(floor).and_then(|floor_entry| floor_entry.channels.get_mut(channel_index)).ok_or("no such floor or channel")?;
        *channel.fixtures.get_mut(fixture).ok_or("no such fixture")? = level.clamp(0.0, 1.0);
        Ok(())
    }

    /// Bumps a zone, or one fixture of it, to full from `time`, or lets it go.
    pub fn bump(&mut self, floor: usize, channel_index: usize, fixture: Option<usize>, held: bool, time: f64) -> Result<(), String> {
        let channel = self.floors.get_mut(floor).and_then(|floor_entry| floor_entry.channels.get_mut(channel_index)).ok_or("no such floor or channel")?;
        let until = match fixture {
            Some(number) => channel.fixtures_bumped_until.get_mut(number).ok_or("no such fixture")?,
            None => &mut channel.bumped_until,
        };
        *until = if held { time + BUMP_SECONDS } else { 0.0 };
        Ok(())
    }

    /// Stores the levels of floor `floor` (now) into scene `scene_index`, or as a new scene `name` when `scene_index` is past the end.
    pub fn store(&mut self, floor: usize, scene_index: usize, name: Option<&str>, time: f64) -> Result<(), String> {
        let floor_entry = self.floors.get_mut(floor).ok_or("no such floor")?;
        let levels = [0, 1, 2, 3].map(|index| floor_entry.channels[index].at(time));
        let name = name.map(|given| given.chars().take(LONGEST_NAME).collect::<String>());
        let name = name.as_deref();
        if scene_index < self.scenes.len() {
            self.scenes[scene_index].levels = levels;
            if let Some(given_name) = name {
                self.scenes[scene_index].name = given_name.to_uppercase();
            }
        } else if self.scenes.len() >= MOST_SCENES {
            return Err(format!("{MOST_SCENES} scenes at most: store over one"));
        } else {
            self.scenes.push(Scene { name: name.unwrap_or("SCENE").to_uppercase(), levels });
        }
        Ok(())
    }

    /// Gives the outputs (level × master) of every floor at time `time`, 0 … 1.
    pub fn outputs(&mut self, time: f64) -> Vec<[f64; 4]> {
        let master = self.master;
        self.floors.iter_mut().map(|floor| [0, 1, 2, 3].map(|index| floor.channels[index].at(time) * master)).collect()
    }

    /// True while any channel fades.
    pub fn fading(&self) -> bool {
        self.floors.iter().any(|floor| floor.channels.iter().any(Channel::fading))
    }

    /// Gives the desk as JSON (JavaScript Object Notation) at time `time` (GET and the file).
    pub fn json(&mut self, time: f64) -> Value {
        let master = self.master;
        let fading = self.fading();
        json!({
            "floors": self.floors.iter_mut().map(|floor| json!({
                "name": floor.name,
                "channels": floor.channels.iter_mut().enumerate().map(|(index, channel)| {
                    let level = channel.at(time);
                    json!({"name": CHANNELS[index], "level": round(level), "cct": round(channel.colour_temperature), "kelvin": kelvin(channel.colour_temperature), "out": round(level * master), "fixtures": channel.fixtures.map(round)})
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "scenes": self.scenes.iter().map(|scene| json!({"name": scene.name, "levels": scene.levels})).collect::<Vec<_>>(),
            "live": self.live, "armed": self.armed, "armed_name": self.scenes.get(self.armed).map(|scene| scene.name.clone()),
            "live_name": self.live.and_then(|live| self.scenes.get(live)).map(|scene| scene.name.clone()),
            "fade_s": self.fade_seconds, "master": round(self.master), "fading": fading,
        })
    }
}

/// Rounds to 0.001 (so a parameter does not change for a float's last digit).
fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// Gives the colour temperature in Kelvin of 0 … 1 (SPOG's tempK: 3200 … 5600 K).
pub fn kelvin(time: f64) -> u32 {
    (3200.0 + time.clamp(0.0, 1.0) * 2400.0).round() as u32
}

/// Gives an 8-bit DMX (Digital Multiplex lighting control) value of 0 … 1.
pub fn dmx(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GO fades from NEWS to INTERVIEW over 3 s (half way at 1.5 s), then arms WIDE; BACK goes back to NEWS.
    #[test]
    fn go_fades_and_back_returns() {
        let mut desk = Desk::default();
        desk.go(10.0);
        assert_eq!((desk.live, desk.armed), (Some(1), 2));
        let mid = desk.outputs(11.5)[0][0];
        assert!((mid - 0.775).abs() < 1e-9, "KEY half way 0.85 → 0.7: {mid}");
        assert!(desk.fading());
        assert_eq!(desk.outputs(13.0)[1], [0.7, 0.6, 0.6, 0.5]);
        assert!(!desk.fading());
        desk.back(20.0);
        assert_eq!(desk.live, Some(0));
        assert_eq!(desk.outputs(30.0)[0], [0.85, 0.45, 0.7, 0.6]);
    }

    /// The master scales; a fader by hand stops its fade; STORE keeps a floor's levels as a scene.
    #[test]
    fn master_hand_and_store() {
        let mut desk = Desk { master: 0.5, ..Default::default() };
        assert_eq!(desk.outputs(0.0)[0][0], 0.425);
        desk.go(0.0);
        desk.set(0, 1, 0.1).unwrap();
        assert_eq!(desk.outputs(1.0)[0][1], 0.05, "the hand wins");
        desk.store(0, 99, Some("mine"), 5.0).unwrap();
        assert_eq!(desk.scenes.last().unwrap().name, "MINE");
        desk.store(0, 0, Some(&"n".repeat(5000)), 5.0).unwrap();
        assert_eq!(desk.scenes[0].name.len(), LONGEST_NAME);
        while desk.store(0, usize::MAX, None, 5.0).is_ok() {}
        assert_eq!(desk.scenes.len(), MOST_SCENES, "a new one only while there is room");
        assert!(desk.set(5, 0, 1.0).is_err());
        assert_eq!(dmx(1.0), 255);
        assert_eq!(kelvin(0.5), 4400);
    }
}
