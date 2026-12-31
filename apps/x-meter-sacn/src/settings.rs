// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the meters' sACN output, in meter-sacn.json beside the Tap log.
//!
//! Why a separate file: reading, checking and saving the settings is one job. A POST is checked whole before any of
//! it changes, so a bad field changes nothing. SACN (Streaming Architecture for Control Networks) is OFF until someone turns it on.

use crate::bar::Law;
use crate::patch::Mode;
use crate::scale::Scale;
use serde_json::{json, Map, Value};

/// The colour sets of the lamps.
pub const COLOURS: [&str; 2] = ["CLASSIC", "MXL"];

/// The most flows in the list of meters: the desk has 1024 universes at most.
const MOST_METERS: usize = 1024;

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// SACN on: the Tap sends. Off by default.
    pub enabled: bool,
    /// the first universe (1 … 63999)
    pub universe: u16,
    /// the first DMX (Digital Multiplex lighting control) address in it (1 … 512)
    pub address: usize,
    pub mode: Mode,
    pub scale: Scale,
    pub law: Law,
    /// CLASSIC or MXL (Media eXchange Layer)
    pub colours: String,
    /// an unlit lamp, % of its colour (0 = black)
    pub unlit: f64,
    /// every lamp, % (the master of the meters' lamps)
    pub level: f64,
    /// sACN priority 0 … 200
    pub priority: u8,
    /// "" = multicast 239.255.hi.lo, else one unicast IPv4 (Internet Protocol version 4) address
    pub destination: String,
    /// the network interface of the multicast packets, by name or IPv4 address; "" = the system picks
    pub interface: String,
    /// the flows metered, in order; empty = the default set, or every flow with `every_flow`
    pub meters: Vec<String>,
    /// with no list: every born audio flow of the home domain, not only the default set
    pub every_flow: bool,
    /// the most universes sent (a cap on the network load)
    pub maximum_universes: usize,
    /// the source's CID (made once, kept)
    pub cid: String,
    /// the source name a lighting desk shows
    pub name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false, universe: 1, address: 1, mode: Mode::Rgb, scale: Scale::Std, law: Law::Pod22,
            colours: "CLASSIC".into(), unlit: 0.0, level: 100.0, priority: wbs_sacn::PRIORITY_DEFAULT, destination: String::new(), interface: String::new(),
            meters: Vec::new(), every_flow: false, maximum_universes: 64, cid: String::new(), name: "WBS METERS".into(),
        }
    }
}

impl Settings {
    /// Gives the settings as JSON (JavaScript Object Notation) (GET and the file).
    pub fn json(&self) -> Value {
        json!({
            "enabled": self.enabled, "universe": self.universe, "address": self.address, "mode": self.mode.name(),
            "scale": self.scale.name(), "law": self.law.name(), "colours": self.colours, "unlit": self.unlit,
            "level": self.level, "priority": self.priority, "dest": self.destination, "interface": self.interface, "meters": self.meters,
            "every_flow": self.every_flow, "max_universes": self.maximum_universes, "cid": self.cid, "name": self.name,
        })
    }

    /// Applies the fields of `d` that are there. Checks every field first: an error names the field and changes nothing.
    pub fn apply(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let mut next = self.clone();
        let number = |key: &str, low: f64, high: f64| -> Result<Option<f64>, String> {
            match fields.get(key) {
                None => Ok(None),
                Some(value) => match value.as_f64() {
                    Some(number_value) if (low..=high).contains(&number_value) => Ok(Some(number_value)),
                    _ => Err(format!("{key}: a number {low} … {high}")),
                },
            }
        };
        let word = |key: &str| -> Result<Option<&str>, String> {
            match fields.get(key) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.as_str())),
                Some(_) => Err(format!("{key}: text")),
            }
        };
        if let Some(value) = fields.get("enabled") {
            next.enabled = value.as_bool().ok_or("enabled: true or false")?;
        }
        if let Some(value) = number("universe", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64)? {
            next.universe = value as u16;
        }
        if let Some(value) = number("address", 1.0, 512.0)? {
            next.address = value as usize;
        }
        if let Some(text) = word("mode")? {
            next.mode = Mode::parse(text).ok_or("mode: RGB, RGBW or DIMMER")?;
        }
        if let Some(text) = word("scale")? {
            next.scale = Scale::parse(text).ok_or("scale: STD, EXT or WIDE")?;
        }
        if let Some(text) = word("law")? {
            next.law = Law::parse(text).ok_or("law: POD-22, VU or PPM")?;
        }
        if let Some(text) = word("colours")? {
            let text = text.to_ascii_uppercase();
            if !COLOURS.contains(&text.as_str()) {
                return Err("colours: CLASSIC or MXL".into());
            }
            next.colours = text;
        }
        if let Some(value) = number("unlit", 0.0, 100.0)? {
            next.unlit = value;
        }
        if let Some(value) = number("level", 0.0, 100.0)? {
            next.level = value;
        }
        if let Some(value) = number("priority", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64)? {
            next.priority = value as u8;
        }
        if let Some(text) = word("dest")? {
            wbs_sacn::Destination::parse(text)?;
            next.destination = if text.trim().eq_ignore_ascii_case("multicast") { String::new() } else { text.trim().to_string() };
        }
        if let Some(text) = word("interface")? {
            wbs_sys::find_interface(text, &wbs_sys::version_4_interfaces())?;
            next.interface = wbs_sys::interface_setting(text);
        }
        if let Some(value) = fields.get("meters") {
            let list = value.as_array().ok_or("meters: a list of flow ids ([] = no list)")?;
            if list.len() > MOST_METERS {
                return Err(format!("meters: at most {MOST_METERS} flows"));
            }
            next.meters = list.iter().map(|value| value.as_str().map(String::from).ok_or("meters: flow ids are text")).collect::<Result<_, _>>()?;
            // each flow once, at its first place
            let mut seen = std::collections::HashSet::new();
            next.meters.retain(|flow| seen.insert(flow.clone()));
        }
        if let Some(value) = fields.get("every_flow") {
            next.every_flow = value.as_bool().ok_or("every_flow: true or false")?;
        }
        if let Some(value) = number("max_universes", 1.0, 1024.0)? {
            next.maximum_universes = value as usize;
        }
        if let Some(text) = word("name")? {
            next.name = text.chars().take(63).collect();
        }
        *self = next;
        Ok(())
    }

    /// Reads the settings from a JSON file text (missing or bad fields keep their defaults; SACN stays as saved).
    pub fn from_json(value: &Value) -> Settings {
        let mut settings = Settings::default();
        if let Some(object) = value.as_object() {
            // each field alone, so that one bad field does not lose the others
            for (key, field) in object {
                let mut one = Map::new();
                one.insert(key.clone(), field.clone());
                let _ = settings.apply(&one);
            }
            // a saved destination is kept even when it cannot be used: the sender then says why and sends nothing
            if let Some(destination) = object.get("dest").and_then(|destination| destination.as_str()) {
                settings.destination = destination.to_string();
            }
            // the same for the interface: it can be away at the start, and must not turn into the system's choice
            if let Some(interface) = object.get("interface").and_then(|interface| interface.as_str()) {
                settings.interface = wbs_sys::interface_setting(interface);
            }
            if let Some(cid) = object.get("cid").and_then(|cid| cid.as_str()).filter(|cid| wbs_sacn::Cid::parse(cid).is_some()) {
                settings.cid = cid.to_string();
            }
        }
        settings
    }
}

/// Gives the path of meter-sacn.json: beside the Tap log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("meter-sacn.json")
}

/// Loads the settings, and makes and saves the CID the first time.
pub fn load() -> Settings {
    let json_value = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
    let mut settings = Settings::from_json(&json_value);
    if settings.cid.is_empty() {
        settings.cid = wbs_sacn::Cid::random().to_string();
        save(&settings);
    }
    settings
}

/// Gives the path of meter-sacn-places.json: beside the Tap log.
fn places_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("meter-sacn-places.json")
}

/// The slot of each bar (patch.rs). Only "re-address" empties it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub places: Vec<String>,
}

impl Places {
    /// Reads the file (missing or bad: no places yet).
    pub fn load() -> Places {
        let saved = std::fs::read_to_string(places_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        Places::from_json(&saved)
    }

    /// Reads the file's value. A file of an earlier version also holds the meter list it was made for: not read now.
    fn from_json(saved: &Value) -> Places {
        Places { places: saved["places"].as_array().into_iter().flatten().filter_map(|entry| entry.as_str().map(String::from)).collect() }
    }

    /// Saves the file. Why: the addresses stay over a restart of the Tap. A write error is ignored.
    pub fn save(&self) {
        let _ = std::fs::write(places_path(), json!({"places": self.places}).to_string());
    }
}

/// Saves the settings. A write error is ignored (the settings still work until the Tap stops).
pub fn save(settings: &Settings) {
    let _ = std::fs::write(path(), settings.json().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off by default; a good POST applies whole; a bad field changes nothing and names itself.
    #[test]
    fn apply_checks_first() {
        let mut settings = Settings::default();
        assert!(!settings.enabled);
        let ok = json!({"enabled": true, "universe": 20, "mode": "rgbw", "dest": "127.0.0.1", "meters": ["a", "b"]});
        settings.apply(ok.as_object().unwrap()).unwrap();
        assert_eq!((settings.enabled, settings.universe, settings.mode, settings.destination.as_str(), settings.meters.len()), (true, 20, Mode::Rgbw, "127.0.0.1", 2));
        let before = settings.clone();
        let bad = json!({"universe": 5, "priority": 201});
        assert_eq!(settings.apply(bad.as_object().unwrap()).unwrap_err(), "priority: a number 0 … 200");
        assert_eq!(settings, before);
        assert!(settings.apply(json!({"dest": "nowhere"}).as_object().unwrap()).is_err());
        assert!(settings.apply(json!({"dest": "fe80::1"}).as_object().unwrap()).unwrap_err().contains("IPv6 address cannot be used"));
        assert_eq!(settings, before);
        assert!(settings.apply(json!({"meters": vec!["a"; MOST_METERS + 1]}).as_object().unwrap()).is_err());
        settings.apply(json!({"meters": ["b", "a", "b"]}).as_object().unwrap()).unwrap();
        assert_eq!(settings.meters, ["b", "a"], "each flow once");
        // an address saved by an earlier version stays, and does not turn into multicast
        assert_eq!(Settings::from_json(&json!({"dest": "fe80::1"})).destination, "fe80::1");
        assert!(settings.apply(json!({"universe": 0}).as_object().unwrap()).is_err());
    }

    /// The interface is checked at a POST and stored; a saved one that is away stays as it is.
    #[test]
    fn interface_setting() {
        let mut settings = Settings::default();
        settings.apply(json!({"interface": "127.0.0.1"}).as_object().unwrap()).unwrap();
        assert_eq!(settings.interface, "127.0.0.1");
        assert!(settings.apply(json!({"interface": "192.0.2.1"}).as_object().unwrap()).unwrap_err().contains("192.0.2.1"));
        assert_eq!(settings.interface, "127.0.0.1");
        settings.apply(json!({"interface": "system"}).as_object().unwrap()).unwrap();
        assert_eq!(settings.interface, "");
        assert_eq!(Settings::from_json(&json!({"interface": "lighting0"})).interface, "lighting0");
    }

    /// A places file of an earlier version, with its meter list, still loads.
    #[test]
    fn an_old_places_file_loads() {
        assert_eq!(Places::from_json(&json!({"meters": ["a"], "places": ["a#0", "a#1"]})).places, ["a#0", "a#1"]);
    }

    /// The file round trip keeps every field and the CID.
    #[test]
    fn file_round_trip() {
        let mut settings = Settings { cid: wbs_sacn::Cid::random().to_string(), ..Default::default() };
        settings.apply(json!({"scale": "WIDE", "law": "VU", "colours": "mxl", "unlit": 5, "priority": 150, "every_flow": true}).as_object().unwrap()).unwrap();
        assert_eq!(Settings::from_json(&settings.json()), settings);
    }
}
