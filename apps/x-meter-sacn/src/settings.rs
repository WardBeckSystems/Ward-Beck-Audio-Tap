// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the meters' sACN output, in meter-sacn.json beside the Tap log.
//!
//! Why a separate file: reading, checking and saving the settings is one job. A POST is checked whole before any of
//! it changes, so a bad field changes nothing. SACN is OFF until someone turns it on.

use crate::bar::Law;
use crate::patch::Mode;
use crate::scale::Scale;
use serde_json::{json, Map, Value};

/// The colour sets of the lamps.
pub const COLOURS: [&str; 2] = ["CLASSIC", "MXL"];

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// SACN on: the Tap sends. Off by default.
    pub enabled: bool,
    /// the first universe (1 … 63999)
    pub universe: u16,
    /// the first DMX address in it (1 … 512)
    pub address: usize,
    pub mode: Mode,
    pub scale: Scale,
    pub law: Law,
    /// CLASSIC or MXL
    pub colours: String,
    /// an unlit lamp, % of its colour (0 = black)
    pub unlit: f64,
    /// every lamp, % (the master of the meters' lamps)
    pub level: f64,
    /// sACN priority 0 … 200
    pub priority: u8,
    /// "" = multicast 239.255.hi.lo, else one unicast IP address
    pub dest: String,
    /// the flows metered, in order; empty = every born audio flow of the home domain
    pub meters: Vec<String>,
    /// the most universes sent (a cap on the network load)
    pub max_universes: usize,
    /// the source's CID (made once, kept)
    pub cid: String,
    /// the source name a lighting desk shows
    pub name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false, universe: 1, address: 1, mode: Mode::Rgb, scale: Scale::Std, law: Law::Pod22,
            colours: "CLASSIC".into(), unlit: 0.0, level: 100.0, priority: wbs_sacn::PRIORITY_DEFAULT, dest: String::new(),
            meters: Vec::new(), max_universes: 64, cid: String::new(), name: "WBS METERS".into(),
        }
    }
}

impl Settings {
    /// Gives the settings as JSON (GET and the file).
    pub fn json(&self) -> Value {
        json!({
            "enabled": self.enabled, "universe": self.universe, "address": self.address, "mode": self.mode.name(),
            "scale": self.scale.name(), "law": self.law.name(), "colours": self.colours, "unlit": self.unlit,
            "level": self.level, "priority": self.priority, "dest": self.dest, "meters": self.meters,
            "max_universes": self.max_universes, "cid": self.cid, "name": self.name,
        })
    }

    /// Applies the fields of `d` that are there. Checks every field first: an error names the field and changes nothing.
    pub fn apply(&mut self, d: &Map<String, Value>) -> Result<(), String> {
        let mut n = self.clone();
        let num = |k: &str, lo: f64, hi: f64| -> Result<Option<f64>, String> {
            match d.get(k) {
                None => Ok(None),
                Some(v) => match v.as_f64() {
                    Some(x) if (lo..=hi).contains(&x) => Ok(Some(x)),
                    _ => Err(format!("{k}: a number {lo} … {hi}")),
                },
            }
        };
        let word = |k: &str| -> Result<Option<&str>, String> {
            match d.get(k) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.as_str())),
                Some(_) => Err(format!("{k}: text")),
            }
        };
        if let Some(v) = d.get("enabled") {
            n.enabled = v.as_bool().ok_or("enabled: true or false")?;
        }
        if let Some(x) = num("universe", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64)? {
            n.universe = x as u16;
        }
        if let Some(x) = num("address", 1.0, 512.0)? {
            n.address = x as usize;
        }
        if let Some(s) = word("mode")? {
            n.mode = Mode::parse(s).ok_or("mode: RGB, RGBW or DIMMER")?;
        }
        if let Some(s) = word("scale")? {
            n.scale = Scale::parse(s).ok_or("scale: STD, EXT or WIDE")?;
        }
        if let Some(s) = word("law")? {
            n.law = Law::parse(s).ok_or("law: POD-22, VU or PPM")?;
        }
        if let Some(s) = word("colours")? {
            let s = s.to_ascii_uppercase();
            if !COLOURS.contains(&s.as_str()) {
                return Err("colours: CLASSIC or MXL".into());
            }
            n.colours = s;
        }
        if let Some(x) = num("unlit", 0.0, 100.0)? {
            n.unlit = x;
        }
        if let Some(x) = num("level", 0.0, 100.0)? {
            n.level = x;
        }
        if let Some(x) = num("priority", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64)? {
            n.priority = x as u8;
        }
        if let Some(s) = word("dest")? {
            wbs_sacn::Destination::parse(s)?;
            n.dest = if s.trim().eq_ignore_ascii_case("multicast") { String::new() } else { s.trim().to_string() };
        }
        if let Some(v) = d.get("meters") {
            let list = v.as_array().ok_or("meters: a list of flow ids ([] = all)")?;
            n.meters = list.iter().map(|x| x.as_str().map(String::from).ok_or("meters: flow ids are text")).collect::<Result<_, _>>()?;
        }
        if let Some(x) = num("max_universes", 1.0, 1024.0)? {
            n.max_universes = x as usize;
        }
        if let Some(s) = word("name")? {
            n.name = s.chars().take(63).collect();
        }
        *self = n;
        Ok(())
    }

    /// Reads the settings from a JSON file text (missing or bad fields keep their defaults; SACN stays as saved).
    pub fn from_json(v: &Value) -> Settings {
        let mut s = Settings::default();
        if let Some(m) = v.as_object() {
            // each field alone, so that one bad field does not lose the others
            for (k, x) in m {
                let mut one = Map::new();
                one.insert(k.clone(), x.clone());
                let _ = s.apply(&one);
            }
            if let Some(c) = m.get("cid").and_then(|c| c.as_str()).filter(|c| wbs_sacn::Cid::parse(c).is_some()) {
                s.cid = c.to_string();
            }
        }
        s
    }
}

/// Gives the path of meter-sacn.json: beside the Tap log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("meter-sacn.json")
}

/// Loads the settings, and makes and saves the CID the first time.
pub fn load() -> Settings {
    let v = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    let mut s = Settings::from_json(&v);
    if s.cid.is_empty() {
        s.cid = wbs_sacn::Cid::random().to_string();
        save(&s);
    }
    s
}

/// Gives the path of meter-sacn-places.json: beside the Tap log.
fn places_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("meter-sacn-places.json")
}

/// The slot of each bar (patch.rs) and the meter list they were made for. A new list starts the places afresh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub meters: Vec<String>,
    pub places: Vec<String>,
}

impl Places {
    /// Reads the file (missing or bad: no places yet).
    pub fn load() -> Places {
        let saved = std::fs::read_to_string(places_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        let texts = |value: &Value| value.as_array().into_iter().flatten().filter_map(|entry| entry.as_str().map(String::from)).collect();
        Places { meters: texts(&saved["meters"]), places: texts(&saved["places"]) }
    }

    /// Saves the file. Why: the addresses stay over a restart of the Tap. A write error is ignored.
    pub fn save(&self) {
        let _ = std::fs::write(places_path(), json!({"meters": self.meters, "places": self.places}).to_string());
    }
}

/// Saves the settings. A write error is ignored (the settings still work until the Tap stops).
pub fn save(s: &Settings) {
    let _ = std::fs::write(path(), s.json().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off by default; a good POST applies whole; a bad field changes nothing and names itself.
    #[test]
    fn apply_checks_first() {
        let mut s = Settings::default();
        assert!(!s.enabled);
        let ok = json!({"enabled": true, "universe": 20, "mode": "rgbw", "dest": "127.0.0.1", "meters": ["a", "b"]});
        s.apply(ok.as_object().unwrap()).unwrap();
        assert_eq!((s.enabled, s.universe, s.mode, s.dest.as_str(), s.meters.len()), (true, 20, Mode::Rgbw, "127.0.0.1", 2));
        let before = s.clone();
        let bad = json!({"universe": 5, "priority": 201});
        assert_eq!(s.apply(bad.as_object().unwrap()).unwrap_err(), "priority: a number 0 … 200");
        assert_eq!(s, before);
        assert!(s.apply(json!({"dest": "nowhere"}).as_object().unwrap()).is_err());
        assert!(s.apply(json!({"universe": 0}).as_object().unwrap()).is_err());
    }

    /// The file round trip keeps every field and the CID.
    #[test]
    fn file_round_trip() {
        let mut s = Settings { cid: wbs_sacn::Cid::random().to_string(), ..Default::default() };
        s.apply(json!({"scale": "WIDE", "law": "VU", "colours": "mxl", "unlit": 5, "priority": 150}).as_object().unwrap()).unwrap();
        assert_eq!(Settings::from_json(&s.json()), s);
    }
}
