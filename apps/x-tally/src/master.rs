// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TALLY MASTER and the TSL (Television Systems Limited tally protocol) OUT destinations, with no I/O.
//!
//! Why a separate file: who lights what is one job, apart from the sockets (lib.rs). The control elements come from
//! SPOG (Like.audio SPOG)'s signaling editor (LikeDotAudio/APK.softapp.SPOG, ours): the LIVE / REH mode, programme red / preview green, a lamp
//! per camera.
//!
//! - LIVE: programme red, preset green.
//! - REH (rehearsal): programme amber, preset green; nothing red goes out, so no camera operator thinks it is air.
//! - TEST ALL: every lamp red (amber in REH) while it is held on.

use crate::tsl::Colour;
use serde_json::{json, Map, Value};

/// The lamps of the TALLY MASTER (cameras, monitors …). Why: SPOG's grid of cams; 16 covers a truck.
pub const LAMPS: usize = 16;
/// The TSL (Television Systems Limited tally protocol) OUT destinations (multiviewer, replay, cameras …).
pub const DESTINATIONS: usize = 8;
/// The sources of the VISION MIXER (vmix/src/1 … 28).
pub const SOURCES: usize = 28;
/// The highest PTZ (Pan-Tilt-Zoom) camera number a lamp can light (the PTZ bucket's CAMERA parameter goes to 64).
pub const CAMERAS: usize = 64;

/// LIVE or REH. Why: the MODE keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Live,
    Reh,
}

/// The TSL version of a destination. Why: the v3.1 / v5 keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V31,
    V5,
}

/// One TSL destination. Why: per destination: name, host, port, UDP (User Datagram Protocol) / TCP (Transmission Control Protocol), version, address, ON.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tcp: bool,
    pub version: Version,
    /// the first display: v3.1 address (0 … 126 - 15), v5 index; lamp n goes to address + n - 1
    pub address: u16,
    /// v5 screen
    pub screen: u16,
    pub on: bool,
}

/// The whole TALLY bucket. Why: one state for the API (Application Programming Interface), the lamps and the sender.
#[derive(Clone, Debug)]
pub struct Master {
    pub mode: Mode,
    pub test: bool,
    /// lamp n ← source map[n-1] (1-based; 0 = nothing)
    pub map: [usize; LAMPS],
    /// lamp n → PTZ camera cams[n-1] (0 = none). Kept in the STATEBASE, not tally.json (cams.rs, XTM (Ward-Beck XTM console)#203).
    pub cams: [u32; LAMPS],
    pub destinations: [Destination; DESTINATIONS],
}

impl Default for Master {
    fn default() -> Master {
        const NAMES: [&str; DESTINATIONS] = ["MULTIVIEWER", "REPLAY", "CAMERAS", "DEST 4", "DEST 5", "DEST 6", "DEST 7", "DEST 8"];
        Master {
            mode: Mode::Live,
            test: false,
            map: std::array::from_fn(|index| index + 1),
            cams: [0; LAMPS],
            destinations: std::array::from_fn(|index| Destination {
                name: NAMES[index].into(),
                host: String::new(),
                // the default TSL ports: 8900 (FlowXer's default receiver), v3.1 often 4000
                port: 8900,
                tcp: false,
                version: Version::V5,
                address: 0,
                screen: 0,
                on: false,
            }),
        }
    }
}

/// One lamp's state. Why: the face, the IS-07 tallies and TSL read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lamp {
    pub source: usize,
    pub name: String,
    pub colour: Colour,
}

fn whole_number_in_range(value: &Value, what: &str, lowest: usize, highest: usize) -> Result<usize, String> {
    match value.as_u64() {
        Some(number) if (lowest..=highest).contains(&(number as usize)) => Ok(number as usize),
        _ => Err(format!("{what}: {lowest} … {highest}")),
    }
}
fn flag(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(on) => Ok(*on),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}

impl Master {
    /// Applies a POST body (all of it checked on a copy first). Why: the face, the parameters and LOGIC.
    pub fn apply(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let mut changed = self.clone();
        changed.apply_inner(request)?;
        *self = changed;
        Ok(())
    }

    fn apply_inner(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let given = |key: &str| request.get(key).filter(|value| !value.is_null());
        if let Some(value) = given("mode") {
            self.mode = match value.as_str().unwrap_or("") {
                "live" => Mode::Live,
                "reh" => Mode::Reh,
                _ => return Err("mode: live or reh".into()),
            };
        }
        if let Some(value) = given("test") {
            self.test = flag(value, "test")?;
        }
        if let Some(value) = given("lamp") {
            let lamp = whole_number_in_range(value, "lamp", 1, LAMPS)?;
            if let Some(source) = given("source") {
                self.map[lamp - 1] = whole_number_in_range(source, "source", 0, SOURCES)?;
            }
            if let Some(camera) = given("camera") {
                self.cams[lamp - 1] = whole_number_in_range(camera, "camera", 0, CAMERAS)? as u32;
            }
        }
        if let Some(value) = given("dest") {
            let index = whole_number_in_range(value, "dest", 1, DESTINATIONS)? - 1;
            let destination = &mut self.destinations[index];
            if let Some(value) = given("name") {
                destination.name = value.as_str().ok_or("name: text")?.trim().to_uppercase();
            }
            if let Some(value) = given("host") {
                let host = value.as_str().ok_or("host: an address")?.trim().to_string();
                if !host.is_empty() && host.parse::<std::net::IpAddr>().is_err() && !host.chars().all(|camera| camera.is_ascii_alphanumeric() || camera == '.' || camera == '-') {
                    return Err("host: an IP address or a host name".into());
                }
                destination.host = host;
            }
            if let Some(value) = given("port") {
                destination.port = whole_number_in_range(value, "port", 1, 65535)? as u16;
            }
            if let Some(value) = given("proto") {
                destination.tcp = match value.as_str().unwrap_or("") {
                    "udp" => false,
                    "tcp" => true,
                    _ => return Err("proto: udp or tcp".into()),
                };
            }
            if let Some(value) = given("version") {
                destination.version = match value.as_str().unwrap_or("") {
                    "3.1" | "v3.1" => Version::V31,
                    "5" | "5.0" | "v5" => Version::V5,
                    _ => return Err("version: 3.1 or 5".into()),
                };
            }
            if let Some(value) = given("address") {
                destination.address = whole_number_in_range(value, "address", 0, 65534)? as u16;
            }
            if let Some(value) = given("screen") {
                destination.screen = whole_number_in_range(value, "screen", 0, 65535)? as u16;
            }
            if let Some(value) = given("on") {
                destination.on = flag(value, "on")?;
            }
            if destination.on && destination.host.is_empty() {
                return Err("on: set the host first".into());
            }
            if destination.version == Version::V31 && destination.address as usize + LAMPS - 1 > 126 {
                return Err(format!("address: 0 … {} for TSL 3.1 (16 lamps)", 127 - LAMPS));
            }
        }
        Ok(())
    }

    /// The colour of lamp `l` (0-based) from what is on air. Why: the one rule of the bucket (the file's header).
    pub fn colour(&self, lamp: usize, program: &[usize], preview: &[usize]) -> Colour {
        let red = if self.mode == Mode::Reh { Colour::Amber } else { Colour::Red };
        if self.test {
            return red;
        }
        let source = self.map[lamp];
        if source == 0 {
            Colour::Off
        } else if program.contains(&source) {
            red
        } else if preview.contains(&source) {
            Colour::Green
        } else {
            Colour::Off
        }
    }

    /// Every lamp, from what is on air and the source names. Why: the API, the tallies and TSL.
    pub fn lamps(&self, program: &[usize], preview: &[usize], names: &dyn Fn(usize) -> String) -> Vec<Lamp> {
        (0..LAMPS)
            .map(|lamp| {
                let source = self.map[lamp];
                Lamp { source, name: if source == 0 { String::new() } else { names(source) }, colour: self.colour(lamp, program, preview) }
            })
            .collect()
    }
}

/// The settings as JSON (JavaScript Object Notation) (tally.json). Why: they stay after a restart.
pub fn to_json(master: &Master) -> Value {
    json!({
        "mode": if master.mode == Mode::Reh { "reh" } else { "live" },
        "map": master.map,
        "dests": master.destinations.iter().map(|destination| json!({"name": destination.name, "host": destination.host, "port": destination.port, "proto": if destination.tcp { "tcp" } else { "udp" },
            "version": if destination.version == Version::V31 { "3.1" } else { "5" }, "address": destination.address, "screen": destination.screen, "on": destination.on})).collect::<Vec<_>>(),
    })
}

/// Reads tally.json over the defaults; a bad part keeps its default. TEST is never saved on.
pub fn from_json(saved: &Value) -> Master {
    let mut master = Master::default();
    if saved["mode"] == "reh" {
        master.mode = Mode::Reh;
    }
    for (slot, stored) in master.map.iter_mut().zip(saved["map"].as_array().into_iter().flatten()) {
        *slot = stored.as_u64().unwrap_or(0).min(SOURCES as u64) as usize;
    }
    for (index, stored) in saved["dests"].as_array().into_iter().flatten().enumerate().take(DESTINATIONS) {
        if let Some(object) = stored.as_object() {
            let mut request = object.clone();
            request.insert("dest".into(), json!(index + 1));
            let mut trial = master.clone();
            if trial.apply(&request).is_ok() {
                master = trial;
            }
        }
    }
    master
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object_of(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    /// LIVE: programme red, preset green; REH: programme amber; TEST: all lit.
    #[test]
    fn colours_by_mode() {
        let mut master = Master::default();
        assert_eq!(master.colour(0, &[1], &[2]), Colour::Red);
        assert_eq!(master.colour(1, &[1], &[2]), Colour::Green);
        assert_eq!(master.colour(2, &[1], &[2]), Colour::Off);
        master.apply(&object_of(json!({"mode": "reh"}))).unwrap();
        assert_eq!(master.colour(0, &[1], &[2]), Colour::Amber);
        master.apply(&object_of(json!({"test": true}))).unwrap();
        assert_eq!(master.colour(5, &[], &[]), Colour::Amber);
    }

    /// The map: lamp 3 ← source 20; 0 is dark.
    #[test]
    fn map_lamps() {
        let mut master = Master::default();
        master.apply(&object_of(json!({"lamp": 3, "source": 20}))).unwrap();
        master.apply(&object_of(json!({"lamp": 4, "source": 0}))).unwrap();
        let lamps = master.lamps(&[20], &[4], &|source| format!("SRC {source}"));
        assert_eq!(lamps[2], Lamp { source: 20, name: "SRC 20".into(), colour: Colour::Red });
        assert_eq!(lamps[3].colour, Colour::Off);
        assert!(master.apply(&object_of(json!({"lamp": 17, "source": 1}))).is_err());
        master.apply(&object_of(json!({"lamp": 3, "camera": 2}))).unwrap();
        assert_eq!(master.cams[2], 2);
        assert!(master.apply(&object_of(json!({"lamp": 3, "camera": 65}))).is_err());
        assert_eq!(from_json(&to_json(&master)).cams, [0; LAMPS], "the camera map is the STATEBASE's, not tally.json's");
    }

    /// A destination checks its host before ON, and the v3.1 address range for 16 lamps.
    #[test]
    fn destination_checks() {
        let mut master = Master::default();
        assert!(master.apply(&object_of(json!({"dest": 1, "on": true}))).is_err());
        master.apply(&object_of(json!({"dest": 1, "host": "10.0.0.7", "port": 4000, "version": "3.1", "proto": "udp", "on": true}))).unwrap();
        assert!(master.apply(&object_of(json!({"dest": 1, "address": 112}))).is_err());
        master.apply(&object_of(json!({"dest": 1, "address": 111}))).unwrap();
        assert!(master.apply(&object_of(json!({"dest": 2, "host": "bad host!"}))).is_err());
        let back = from_json(&to_json(&master));
        assert_eq!(back.destinations[0], master.destinations[0]);
        assert_eq!(back.map, master.map);
    }
}
