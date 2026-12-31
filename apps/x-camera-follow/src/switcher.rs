// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The video switcher behind an interface: what the director needs of one, and the ATEM switcher.
//!
//! Why an interface: another switcher, such as the MXL (Media eXchange Layer) video mixer, needs only these three
//! functions. Why no ATEM protocol here: the BLACKMAGIC plugin (apps/x-blackmagic) keeps the one connection; this file
//! asks it over its API (Application Programming Interface), as each plugin asks another.

use crate::director::Buses;
use serde_json::{json, Value};

/// One input of the switcher.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub source: u16,
    pub name: String,
    pub short: String,
}

/// What a switcher says now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub name: String,
    pub inputs: Vec<Input>,
    pub buses: Buses,
}

pub trait Switcher {
    /// The state now. An error: not connected, with the reason.
    fn seen(&self) -> Result<Seen, String>;
    /// Puts an input on preview.
    fn preview(&self, source: u16) -> Result<(), String>;
    /// Cuts preview to programme.
    fn cut(&self) -> Result<(), String>;
}

/// An ATEM switcher of the BLACKMAGIC plugin.
pub struct Atem {
    /// the device number there, from 1
    pub device: u64,
    /// from 1
    pub mix_effect: u64,
}

const ROUTE: &str = "/api/blackmagic";

impl Atem {
    fn order(&self, key: &str, value: Value) -> Result<(), String> {
        let body = json!({"device": self.device, "mix_effect": self.mix_effect, key: value}).to_string();
        match wbs_plugin::route_post(ROUTE, &body) {
            Some(result) => result.map(|_| ()),
            None => Err("NO BLACKMAGIC PLUGIN".into()),
        }
    }

    /// Reads the switcher from the GET reply of the plugin.
    fn read(&self, reply: &Value) -> Result<Seen, String> {
        let device = reply["devices"].as_array().into_iter().flatten().find(|device| device["number"] == self.device).ok_or("NO SUCH DEVICE")?;
        if device["kind"] != "atem" {
            return Err("NOT A SWITCHER".into());
        }
        if device["connected"] != true {
            return Err(device["error"].as_str().filter(|error| !error.is_empty()).unwrap_or("NOT CONNECTED").to_string());
        }
        let switcher = &device["switcher"];
        let bus = switcher["buses"].as_array().into_iter().flatten().find(|bus| bus["mix_effect"] == self.mix_effect).ok_or("NO SUCH MIX EFFECT")?;
        let source = |value: &Value| value.as_u64().and_then(|number| u16::try_from(number).ok());
        let text = |value: &Value| value.as_str().unwrap_or("").to_string();
        Ok(Seen {
            name: text(&device["name"]),
            inputs: switcher["inputs"].as_array().into_iter().flatten()
                .filter_map(|input| Some(Input { source: source(&input["source"])?, name: text(&input["name"]), short: text(&input["short"]) })).collect(),
            buses: Buses {
                program: source(&bus["program"]).ok_or("NO PROGRAMME")?,
                preview: source(&bus["preview"]).ok_or("NO PREVIEW")?,
                in_transition: bus["in_transition"] == true,
            },
        })
    }
}

impl Switcher for Atem {
    fn seen(&self) -> Result<Seen, String> {
        if self.device == 0 {
            return Err("NO SWITCHER SET".into());
        }
        self.read(&crate::ask(ROUTE).ok_or("NO BLACKMAGIC PLUGIN")?)
    }

    fn preview(&self, source: u16) -> Result<(), String> {
        self.order("preview", json!(source))
    }

    fn cut(&self) -> Result<(), String> {
        self.order("cut", json!(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_read() {
        let mut reply = json!({"devices": [{"number": 2, "kind": "atem", "name": "STUDIO", "connected": true, "switcher": {
            "inputs": [{"source": 1, "name": "CAMERA ONE", "short": "CAM1"}],
            "buses": [{"mix_effect": 1, "program": 1, "preview": 2, "in_transition": true}]}}]});
        let atem = Atem { device: 2, mix_effect: 1 };
        let seen = atem.read(&reply).unwrap();
        assert_eq!(seen.buses, Buses { program: 1, preview: 2, in_transition: true });
        assert_eq!(seen.inputs, [Input { source: 1, name: "CAMERA ONE".into(), short: "CAM1".into() }]);
        assert!(Atem { device: 2, mix_effect: 2 }.read(&reply).is_err(), "no such mix effect");
        assert!(Atem { device: 3, mix_effect: 1 }.read(&reply).is_err(), "no such device");
        reply["devices"][0]["connected"] = json!(false);
        assert_eq!(atem.read(&reply), Err("NOT CONNECTED".into()));
    }
}
