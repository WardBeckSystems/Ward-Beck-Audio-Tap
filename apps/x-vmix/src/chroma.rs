// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CHROMA KEYER's settings and the AMCP (Advanced Media Control Protocol) lines of the outside keyer, with no I/O
//! (XTM.WBSps.ca#271).
//!
//! Why a separate file: the outside keyer is a CasparCG server (github.com/CasparCG/server, run as its own program; no
//! CasparCG code is used), not the FlowXer mixer. This file holds what each of the four keyers is to be, and gives the
//! `MIXER CHROMA` and `MIXER CROP` lines that make it so; chroma_thread.rs sends them and reads them back.
//! `MIXER CROP` is the garbage matte: the picture of the keyed layer is kept inside the four edges only.
//!
//! The values are CasparCG's own: hue in degrees; range, saturation, brightness and softness 0 … 1; spill in degrees of
//! hue on each side of the key colour; spill saturation 1 = the spilled colour keeps its saturation.

use crate::engine::{flag, given, numbered, KEYERS};
use serde_json::{json, Map, Value};

/// The address a new install talks to: a CasparCG server on the same computer, on its AMCP port.
pub const DEFAULT_ADDRESS: &str = "127.0.0.1:5250";
/// The longest video latency that can be set, milliseconds.
pub const LATENCY_MAXIMUM: f64 = 2000.0;
/// How near a value read back must be to the value sent. Why: CasparCG answers with six decimals.
const NEARNESS: f64 = 1e-4;

/// The number settings of a keyer: the name, the lowest, the highest and the value a new keyer has.
pub const NUMBERS: [(&str, f64, f64, f64); 11] = [
    ("hue", 0.0, 360.0, 120.0),
    ("range", 0.0, 1.0, 0.2),
    ("saturation", 0.0, 1.0, 0.2),
    ("brightness", 0.0, 1.0, 0.15),
    // never 0: the keyer's smooth step between the two edges needs a width
    ("softness", 0.01, 1.0, 0.1),
    ("spill", 0.0, 180.0, 40.0),
    ("spill_saturation", 0.0, 1.0, 0.5),
    ("matte_left", 0.0, 1.0, 0.0),
    ("matte_top", 0.0, 1.0, 0.0),
    ("matte_right", 0.0, 1.0, 0.0),
    ("matte_bottom", 0.0, 1.0, 0.0),
];
/// Where the matte's four values start in `NUMBERS`.
const MATTE: usize = 7;

/// One chroma keyer. Why: one layer of the outside keyer, set and read back as a whole.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyer {
    /// someone has set this keyer: only then does the Tap write to its layer
    pub configured: bool,
    pub on: bool,
    /// CasparCG's video channel and layer that this keyer works on
    pub channel: u32,
    pub layer: u32,
    /// the values named in `NUMBERS`, in that order
    pub numbers: [f64; NUMBERS.len()],
    /// the keyer shows its matte instead of the picture (not saved, not in a preset)
    pub show_mask: bool,
}

impl Keyer {
    /// A new keyer: channel 1, layer 10 × its number, green screen. Why: four keyers must not share a layer.
    pub fn new(number: usize) -> Keyer {
        Keyer { configured: false, on: false, channel: 1, layer: 10 * number as u32, numbers: std::array::from_fn(|index| NUMBERS[index].3), show_mask: false }
    }

    /// CasparCG's name of the layer, `channel-layer`.
    pub fn place(&self) -> String {
        format!("{}-{}", self.channel, self.layer)
    }

    /// The values of `MIXER CHROMA` when on: hue, range, saturation, brightness, softness, spill, spill saturation.
    fn chroma_values(&self) -> &[f64] {
        &self.numbers[..MATTE]
    }

    /// The edges of `MIXER CROP`: left, top, right, bottom as places in the picture. Off: the whole picture.
    pub fn crop_edges(&self) -> [f64; 4] {
        if !self.on {
            return [0.0, 0.0, 1.0, 1.0];
        }
        let [left, top, right, bottom] = std::array::from_fn(|edge| self.numbers[MATTE + edge]);
        [left, top, (1.0 - right).max(left), (1.0 - bottom).max(top)]
    }

    /// The line that sets the key.
    pub fn chroma_line(&self) -> String {
        if !self.on {
            return format!("MIXER {} CHROMA 0", self.place());
        }
        let values: Vec<String> = self.chroma_values().iter().map(|value| format!("{value:.6}")).collect();
        format!("MIXER {} CHROMA 1 {} {}", self.place(), values.join(" "), u8::from(self.show_mask))
    }

    /// The line that sets the garbage matte.
    pub fn crop_line(&self) -> String {
        let edges: Vec<String> = self.crop_edges().iter().map(|value| format!("{value:.6}")).collect();
        format!("MIXER {} CROP {}", self.place(), edges.join(" "))
    }

    /// True when the values CasparCG answers to `MIXER CHROMA` are this keyer's. Off: only the switch counts.
    pub fn chroma_matches(&self, answered: &[f64]) -> bool {
        if answered.len() != 9 || (answered[0] != 0.0) != self.on {
            return false;
        }
        !self.on || (near(&answered[1..8], self.chroma_values()) && (answered[8] != 0.0) == self.show_mask)
    }

    /// True when the values CasparCG answers to `MIXER CROP` are this keyer's.
    pub fn crop_matches(&self, answered: &[f64]) -> bool {
        near(answered, &self.crop_edges())
    }

    /// The keyer for GET /api/vmix and vmix.json.
    pub fn json(&self, number: usize) -> Value {
        let mut object = Map::new();
        object.insert("n".into(), json!(number));
        object.insert("configured".into(), json!(self.configured));
        object.insert("on".into(), json!(self.on));
        object.insert("channel".into(), json!(self.channel));
        object.insert("layer".into(), json!(self.layer));
        object.insert("show_mask".into(), json!(self.show_mask));
        for ((name, ..), value) in NUMBERS.iter().zip(self.numbers) {
            object.insert((*name).into(), json!(value));
        }
        Value::Object(object)
    }

    /// Takes a saved keyer over this one; anything missing or wrong keeps its value. The mask view starts off.
    pub fn restore(&mut self, saved: &Value) {
        self.configured = saved["configured"].as_bool().unwrap_or(self.configured);
        self.on = saved["on"].as_bool().unwrap_or(self.on);
        self.channel = saved["channel"].as_u64().filter(|channel| (1..=99).contains(channel)).map_or(self.channel, |channel| channel as u32);
        self.layer = saved["layer"].as_u64().filter(|layer| *layer <= 9999).map_or(self.layer, |layer| layer as u32);
        for ((name, lowest, highest, _), value) in NUMBERS.iter().zip(self.numbers.iter_mut()) {
            *value = saved[*name].as_f64().unwrap_or(*value).clamp(*lowest, *highest);
        }
    }
}

/// True when both lists have the same length and each pair is near.
fn near(left: &[f64], right: &[f64]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(left, right)| (left - right).abs() < NEARNESS)
}

/// The numbers of CasparCG's answer to a `MIXER` question: `201 MIXER OK`, then one line of numbers.
pub fn answered_numbers(status_line: &str, value_line: &str) -> Result<Vec<f64>, String> {
    if !status_line.starts_with("201 ") {
        return Err(status_line.trim().to_string());
    }
    value_line.split_whitespace().map(|word| word.parse::<f64>().map_err(|_| format!("not a number: {word}"))).collect()
}

/// The hue (degrees) of a picked colour `#rrggbb`. Why: PICK sets the key colour from a colour the operator points at.
/// A grey or nearly black colour has no hue to key on.
pub fn hue_of(colour: &str) -> Result<f64, String> {
    let digits = colour.strip_prefix('#').filter(|digits| digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let digits = digits.ok_or("pick: a colour as #rrggbb")?;
    let [red, green, blue] = std::array::from_fn(|part| f64::from(u8::from_str_radix(&digits[2 * part..2 * part + 2], 16).unwrap_or(0)) / 255.0);
    let highest = red.max(green).max(blue);
    let spread = highest - red.min(green).min(blue);
    if highest < 0.15 || spread / highest < 0.2 {
        return Err("pick: that colour is grey or black, there is nothing to key".into());
    }
    let sixth = if highest == red {
        ((green - blue) / spread).rem_euclid(6.0)
    } else if highest == green {
        (blue - red) / spread + 2.0
    } else {
        (red - green) / spread + 4.0
    };
    Ok((sixth * 600.0).round() / 10.0)
}

/// The CHROMA KEYER: the link to the outside keyer and the four keyers. Why: one setting for the API (Application Programming Interface) and vmix.json.
#[derive(Clone, Debug, PartialEq)]
pub struct Chroma {
    /// the Tap talks to the CasparCG server
    pub enabled: bool,
    /// `host:port` of its AMCP port
    pub address: String,
    /// the video delay the keyer adds, as the operator measured it (CasparCG does not report one), milliseconds
    pub latency_milliseconds: f64,
    pub keyers: [Keyer; KEYERS],
}

impl Default for Chroma {
    fn default() -> Chroma {
        Chroma { enabled: false, address: DEFAULT_ADDRESS.into(), latency_milliseconds: 0.0, keyers: std::array::from_fn(|index| Keyer::new(index + 1)) }
    }
}

/// True for `host:port`.
fn is_address(text: &str) -> bool {
    text.rsplit_once(':').is_some_and(|(host, port)| !host.is_empty() && !host.contains(['/', ' ']) && port.parse::<u16>().is_ok_and(|port| port > 0))
}

impl Chroma {
    /// One `{"chroma": {…}}` of a POST: "link", "latency_milliseconds", and "key" with "on", "channel", "layer",
    /// "show_mask", "pick" and the names of `NUMBERS`. All or nothing: a bad value changes nothing.
    pub fn apply(&mut self, posted: &Map<String, Value>) -> Result<(), String> {
        let mut next = self.clone();
        if let Some(link) = given(posted, "link") {
            let link = link.as_object().ok_or("chroma.link: an object")?;
            if let Some(enabled) = given(link, "enabled") {
                next.enabled = flag(enabled, "chroma.link.enabled")?;
            }
            if let Some(address) = given(link, "address") {
                next.address = address.as_str().filter(|address| is_address(address)).ok_or("chroma.link.address: host:port")?.into();
            }
        }
        if let Some(value) = given(posted, "latency_milliseconds") {
            let latency = value.as_f64().ok_or("chroma.latency_milliseconds: a number")?;
            next.latency_milliseconds = latency.clamp(0.0, LATENCY_MAXIMUM);
        }
        if let Some(value) = given(posted, "key") {
            let number = numbered(value, "chroma.key", KEYERS)?;
            next.keyers[number - 1].apply(posted)?;
        }
        *self = next;
        Ok(())
    }

    /// The settings as JSON (JavaScript Object Notation).
    pub fn json(&self) -> Value {
        json!({"enabled": self.enabled, "address": self.address, "latency_milliseconds": self.latency_milliseconds,
            "keyers": self.keyers.iter().enumerate().map(|(index, keyer)| keyer.json(index + 1)).collect::<Vec<_>>()})
    }

    /// Reads the saved settings over the defaults.
    pub fn from_json(saved: &Value) -> Chroma {
        let mut chroma = Chroma { enabled: saved["enabled"].as_bool().unwrap_or(false), ..Chroma::default() };
        if let Some(address) = saved["address"].as_str().filter(|address| is_address(address)) {
            chroma.address = address.into();
        }
        chroma.latency_milliseconds = saved["latency_milliseconds"].as_f64().unwrap_or(0.0).clamp(0.0, LATENCY_MAXIMUM);
        for (keyer, stored) in chroma.keyers.iter_mut().zip(saved["keyers"].as_array().into_iter().flatten()) {
            keyer.restore(stored);
        }
        chroma
    }

    /// Takes the keyers of an ME preset: the key settings and the switch, never the channel and layer (the wiring of
    /// today) and never the mask view. A keyer that was not set up when the preset was stored stays as it is.
    pub fn recall(&mut self, stored: &[Keyer; KEYERS]) {
        for (keyer, stored) in self.keyers.iter_mut().zip(stored).filter(|(_, stored)| stored.configured) {
            keyer.configured = true;
            keyer.on = stored.on;
            keyer.numbers = stored.numbers;
            keyer.show_mask = false;
        }
    }
}

impl Keyer {
    /// The keyer's own names of a POST.
    fn apply(&mut self, posted: &Map<String, Value>) -> Result<(), String> {
        let mut changed = false;
        if let Some(value) = given(posted, "on") {
            self.on = flag(value, "chroma.on")?;
            changed = true;
        }
        if let Some(value) = given(posted, "show_mask") {
            self.show_mask = flag(value, "chroma.show_mask")?;
            changed = true;
        }
        if let Some(value) = given(posted, "channel") {
            self.channel = numbered(value, "chroma.channel", 99)? as u32;
            changed = true;
        }
        if let Some(value) = given(posted, "layer") {
            self.layer = numbered(value, "chroma.layer", 9999)? as u32;
            changed = true;
        }
        if let Some(value) = given(posted, "pick") {
            self.numbers[0] = hue_of(value.as_str().unwrap_or(""))?;
            changed = true;
        }
        for ((name, lowest, highest, _), number) in NUMBERS.iter().zip(self.numbers.iter_mut()) {
            if let Some(value) = given(posted, name) {
                let value = value.as_f64().ok_or_else(|| format!("chroma.{name}: a number"))?;
                *number = value.clamp(*lowest, *highest);
                changed = true;
            }
        }
        self.configured |= changed;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn apply(chroma: &mut Chroma, body: Value) -> Result<(), String> {
        chroma.apply(body.as_object().unwrap())
    }

    /// The lines are CasparCG's: CHROMA with its eight values and CROP with the four edges; off keeps the whole picture.
    #[test]
    fn lines() {
        let mut chroma = Chroma::default();
        assert!(!chroma.keyers[1].configured);
        assert_eq!(chroma.keyers[1].chroma_line(), "MIXER 1-20 CHROMA 0");
        assert_eq!(chroma.keyers[1].crop_line(), "MIXER 1-20 CROP 0.000000 0.000000 1.000000 1.000000");
        apply(&mut chroma, json!({"key": 2, "on": true, "range": 0.25, "matte_left": 0.1, "matte_bottom": 0.2})).unwrap();
        assert!(chroma.keyers[1].configured);
        assert_eq!(chroma.keyers[1].chroma_line(), "MIXER 1-20 CHROMA 1 120.000000 0.250000 0.200000 0.150000 0.100000 40.000000 0.500000 0");
        assert_eq!(chroma.keyers[1].crop_line(), "MIXER 1-20 CROP 0.100000 0.000000 1.000000 0.800000");
    }

    /// The read back must be what was sent; CasparCG's own answers (version 2.5.1) are read.
    #[test]
    fn read_back() {
        let mut chroma = Chroma::default();
        let answered = answered_numbers("201 MIXER OK", "0 0.000000 0.000000 0.000000 0.000000 0.000000 0.000000 1.000000 0").unwrap();
        assert!(chroma.keyers[0].chroma_matches(&answered));
        apply(&mut chroma, json!({"key": 1, "on": true})).unwrap();
        assert!(!chroma.keyers[0].chroma_matches(&answered));
        let answered = answered_numbers("201 MIXER OK", "1 120.000000 0.200000 0.200000 0.150000 0.100000 40.000000 0.500000 0").unwrap();
        assert!(chroma.keyers[0].chroma_matches(&answered));
        assert!(chroma.keyers[0].crop_matches(&[0.0, 0.0, 1.0, 1.0]));
        assert!(answered_numbers("400 ERROR", "MIXER 9-10 CHROMA").is_err());
    }

    /// PICK takes the hue of a colour; grey, black and other text are refused and change nothing.
    #[test]
    fn pick() {
        assert_eq!(hue_of("#00ff00").unwrap(), 120.0);
        assert_eq!(hue_of("#0000FF").unwrap(), 240.0);
        assert_eq!(hue_of("#ff0040").unwrap(), 344.9);
        let mut chroma = Chroma::default();
        for colour in ["#808080", "#000000", "green", "#00ff0", "#00ff0é"] {
            assert!(apply(&mut chroma, json!({"key": 1, "on": true, "pick": colour})).is_err(), "{colour}");
        }
        assert_eq!(chroma, Chroma::default());
    }

    /// Values are held inside their ranges, a bad address is refused and the saved form comes back.
    #[test]
    fn limits_and_round_trip() {
        let mut chroma = Chroma::default();
        assert!(apply(&mut chroma, json!({"link": {"address": "http://10.0.0.5"}})).is_err());
        assert!(apply(&mut chroma, json!({"key": 5, "on": true})).is_err());
        apply(&mut chroma, json!({"link": {"enabled": true, "address": "10.0.0.5:5250"}, "latency_milliseconds": 9000})).unwrap();
        apply(&mut chroma, json!({"key": 3, "on": true, "softness": 0.0, "hue": 400, "layer": 7, "show_mask": true})).unwrap();
        assert_eq!((chroma.latency_milliseconds, chroma.keyers[2].numbers[4], chroma.keyers[2].numbers[0]), (2000.0, 0.01, 360.0));
        let back = Chroma::from_json(&chroma.json());
        chroma.keyers[2].show_mask = false;
        assert_eq!(back, chroma);
    }

    /// A preset brings back the key and its switch, not the wiring, and leaves a keyer it never held.
    #[test]
    fn recall() {
        let mut chroma = Chroma::default();
        apply(&mut chroma, json!({"key": 1, "on": true, "hue": 240})).unwrap();
        let stored = chroma.keyers.clone();
        apply(&mut chroma, json!({"key": 1, "on": false, "hue": 100, "layer": 33})).unwrap();
        apply(&mut chroma, json!({"key": 2, "on": true})).unwrap();
        chroma.recall(&stored);
        assert_eq!((chroma.keyers[0].on, chroma.keyers[0].numbers[0], chroma.keyers[0].layer), (true, 240.0, 33));
        assert!(chroma.keyers[1].on);
    }
}
