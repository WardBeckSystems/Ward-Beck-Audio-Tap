// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TALLY MASTER and the TSL OUT destinations, with no I/O.
//!
//! Why a separate file: who lights what is one job, apart from the sockets (lib.rs). The control elements come from
//! SPOG's signaling editor (LikeDotAudio/APK.softapp.SPOG, ours): the LIVE / REH mode, PGM red / PVW green, a lamp
//! per camera.
//!
//! - LIVE: programme red, preset green.
//! - REH (rehearsal): programme amber, preset green; nothing red goes out, so no camera operator thinks it is air.
//! - TEST ALL: every lamp red (amber in REH) while it is held on.

use crate::tsl::Colour;
use serde_json::{json, Map, Value};

/// The lamps of the TALLY MASTER (cameras, monitors …). Why: SPOG's grid of cams; 16 covers a truck.
pub const LAMPS: usize = 16;
/// The TSL OUT destinations (multiviewer, replay, cameras …).
pub const DESTS: usize = 8;
/// The sources of the VISION MIXER (vmix/src/1 … 28).
pub const SOURCES: usize = 28;
/// The highest PTZ camera number a lamp can light (the PTZ bucket's CAMERA parameter goes to 64).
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

/// One TSL destination. Why: per destination: name, host, port, UDP / TCP, version, address, ON.
#[derive(Clone, Debug, PartialEq)]
pub struct Dest {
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

/// The whole TALLY bucket. Why: one state for the API, the lamps and the sender.
#[derive(Clone, Debug)]
pub struct Master {
    pub mode: Mode,
    pub test: bool,
    /// lamp n ← source map[n-1] (1-based; 0 = nothing)
    pub map: [usize; LAMPS],
    /// lamp n → PTZ camera cams[n-1] (0 = none). Kept in the STATEBASE, not tally.json (cams.rs, XTM#203).
    pub cams: [u32; LAMPS],
    pub dests: [Dest; DESTS],
}

impl Default for Master {
    fn default() -> Master {
        const NAMES: [&str; DESTS] = ["MULTIVIEWER", "REPLAY", "CAMERAS", "DEST 4", "DEST 5", "DEST 6", "DEST 7", "DEST 8"];
        Master {
            mode: Mode::Live,
            test: false,
            map: std::array::from_fn(|i| i + 1),
            cams: [0; LAMPS],
            dests: std::array::from_fn(|i| Dest {
                name: NAMES[i].into(),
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

fn idx(v: &Value, what: &str, lo: usize, hi: usize) -> Result<usize, String> {
    match v.as_u64() {
        Some(n) if (lo..=hi).contains(&(n as usize)) => Ok(n as usize),
        _ => Err(format!("{what}: {lo} … {hi}")),
    }
}
fn flag(v: &Value, what: &str) -> Result<bool, String> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}

impl Master {
    /// Applies a POST body (all of it checked on a copy first). Why: the face, the parameters and LOGIC.
    pub fn apply(&mut self, d: &Map<String, Value>) -> Result<(), String> {
        let mut n = self.clone();
        n.apply_inner(d)?;
        *self = n;
        Ok(())
    }

    fn apply_inner(&mut self, d: &Map<String, Value>) -> Result<(), String> {
        let g = |k: &str| d.get(k).filter(|v| !v.is_null());
        if let Some(v) = g("mode") {
            self.mode = match v.as_str().unwrap_or("") {
                "live" => Mode::Live,
                "reh" => Mode::Reh,
                _ => return Err("mode: live or reh".into()),
            };
        }
        if let Some(v) = g("test") {
            self.test = flag(v, "test")?;
        }
        if let Some(v) = g("lamp") {
            let l = idx(v, "lamp", 1, LAMPS)?;
            if let Some(s) = g("source") {
                self.map[l - 1] = idx(s, "source", 0, SOURCES)?;
            }
            if let Some(c) = g("camera") {
                self.cams[l - 1] = idx(c, "camera", 0, CAMERAS)? as u32;
            }
        }
        if let Some(v) = g("dest") {
            let i = idx(v, "dest", 1, DESTS)? - 1;
            let x = &mut self.dests[i];
            if let Some(v) = g("name") {
                x.name = v.as_str().ok_or("name: text")?.trim().to_uppercase();
            }
            if let Some(v) = g("host") {
                let h = v.as_str().ok_or("host: an address")?.trim().to_string();
                if !h.is_empty() && h.parse::<std::net::IpAddr>().is_err() && !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
                    return Err("host: an IP address or a host name".into());
                }
                x.host = h;
            }
            if let Some(v) = g("port") {
                x.port = idx(v, "port", 1, 65535)? as u16;
            }
            if let Some(v) = g("proto") {
                x.tcp = match v.as_str().unwrap_or("") {
                    "udp" => false,
                    "tcp" => true,
                    _ => return Err("proto: udp or tcp".into()),
                };
            }
            if let Some(v) = g("version") {
                x.version = match v.as_str().unwrap_or("") {
                    "3.1" | "v3.1" => Version::V31,
                    "5" | "5.0" | "v5" => Version::V5,
                    _ => return Err("version: 3.1 or 5".into()),
                };
            }
            if let Some(v) = g("address") {
                x.address = idx(v, "address", 0, 65534)? as u16;
            }
            if let Some(v) = g("screen") {
                x.screen = idx(v, "screen", 0, 65535)? as u16;
            }
            if let Some(v) = g("on") {
                x.on = flag(v, "on")?;
            }
            if x.on && x.host.is_empty() {
                return Err("on: set the host first".into());
            }
            if x.version == Version::V31 && x.address as usize + LAMPS - 1 > 126 {
                return Err(format!("address: 0 … {} for TSL 3.1 (16 lamps)", 127 - LAMPS));
            }
        }
        Ok(())
    }

    /// The colour of lamp `l` (0-based) from what is on air. Why: the one rule of the bucket (the file's header).
    pub fn colour(&self, l: usize, program: &[usize], preview: &[usize]) -> Colour {
        let red = if self.mode == Mode::Reh { Colour::Amber } else { Colour::Red };
        if self.test {
            return red;
        }
        let s = self.map[l];
        if s == 0 {
            Colour::Off
        } else if program.contains(&s) {
            red
        } else if preview.contains(&s) {
            Colour::Green
        } else {
            Colour::Off
        }
    }

    /// Every lamp, from what is on air and the source names. Why: the API, the tallies and TSL.
    pub fn lamps(&self, program: &[usize], preview: &[usize], names: &dyn Fn(usize) -> String) -> Vec<Lamp> {
        (0..LAMPS)
            .map(|l| {
                let s = self.map[l];
                Lamp { source: s, name: if s == 0 { String::new() } else { names(s) }, colour: self.colour(l, program, preview) }
            })
            .collect()
    }
}

/// The settings as JSON (tally.json). Why: they stay after a restart.
pub fn to_json(m: &Master) -> Value {
    json!({
        "mode": if m.mode == Mode::Reh { "reh" } else { "live" },
        "map": m.map,
        "dests": m.dests.iter().map(|d| json!({"name": d.name, "host": d.host, "port": d.port, "proto": if d.tcp { "tcp" } else { "udp" },
            "version": if d.version == Version::V31 { "3.1" } else { "5" }, "address": d.address, "screen": d.screen, "on": d.on})).collect::<Vec<_>>(),
    })
}

/// Reads tally.json over the defaults; a bad part keeps its default. TEST is never saved on.
pub fn from_json(v: &Value) -> Master {
    let mut m = Master::default();
    if v["mode"] == "reh" {
        m.mode = Mode::Reh;
    }
    for (x, j) in m.map.iter_mut().zip(v["map"].as_array().into_iter().flatten()) {
        *x = j.as_u64().unwrap_or(0).min(SOURCES as u64) as usize;
    }
    for (i, j) in v["dests"].as_array().into_iter().flatten().enumerate().take(DESTS) {
        if let Some(o) = j.as_object() {
            let mut b = o.clone();
            b.insert("dest".into(), json!(i + 1));
            let mut t = m.clone();
            if t.apply(&b).is_ok() {
                m = t;
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// LIVE: programme red, preset green; REH: programme amber; TEST: all lit.
    #[test]
    fn colours_by_mode() {
        let mut m = Master::default();
        assert_eq!(m.colour(0, &[1], &[2]), Colour::Red);
        assert_eq!(m.colour(1, &[1], &[2]), Colour::Green);
        assert_eq!(m.colour(2, &[1], &[2]), Colour::Off);
        m.apply(&b(json!({"mode": "reh"}))).unwrap();
        assert_eq!(m.colour(0, &[1], &[2]), Colour::Amber);
        m.apply(&b(json!({"test": true}))).unwrap();
        assert_eq!(m.colour(5, &[], &[]), Colour::Amber);
    }

    /// The map: lamp 3 ← source 20; 0 is dark.
    #[test]
    fn map_lamps() {
        let mut m = Master::default();
        m.apply(&b(json!({"lamp": 3, "source": 20}))).unwrap();
        m.apply(&b(json!({"lamp": 4, "source": 0}))).unwrap();
        let l = m.lamps(&[20], &[4], &|n| format!("SRC {n}"));
        assert_eq!(l[2], Lamp { source: 20, name: "SRC 20".into(), colour: Colour::Red });
        assert_eq!(l[3].colour, Colour::Off);
        assert!(m.apply(&b(json!({"lamp": 17, "source": 1}))).is_err());
        m.apply(&b(json!({"lamp": 3, "camera": 2}))).unwrap();
        assert_eq!(m.cams[2], 2);
        assert!(m.apply(&b(json!({"lamp": 3, "camera": 65}))).is_err());
        assert_eq!(from_json(&to_json(&m)).cams, [0; LAMPS], "the camera map is the STATEBASE's, not tally.json's");
    }

    /// A destination checks its host before ON, and the v3.1 address range for 16 lamps.
    #[test]
    fn dest_checks() {
        let mut m = Master::default();
        assert!(m.apply(&b(json!({"dest": 1, "on": true}))).is_err());
        m.apply(&b(json!({"dest": 1, "host": "10.0.0.7", "port": 4000, "version": "3.1", "proto": "udp", "on": true}))).unwrap();
        assert!(m.apply(&b(json!({"dest": 1, "address": 112}))).is_err());
        m.apply(&b(json!({"dest": 1, "address": 111}))).unwrap();
        assert!(m.apply(&b(json!({"dest": 2, "host": "bad host!"}))).is_err());
        let back = from_json(&to_json(&m));
        assert_eq!(back.dests[0], m.dests[0]);
        assert_eq!(back.map, m.map);
    }
}
