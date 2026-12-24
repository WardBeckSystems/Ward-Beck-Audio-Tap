// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The two units together: what each MIDI (Musical Instrument Digital Interface) message writes, one selected channel
//! for both, and the Tap as the surfaces read it (the parameter registry, FADERS and the rack modules).
//!
//! Why a separate file: this is all of the connection that needs no MIDI port, so the tests run all of it.

use crate::{Meters, Model, Modules, Reading, Surface, Tap, Value, Write};
use serde_json::{json, Value as Json};
use std::cell::OnceCell;

/// The two units, in the order of `Session::surfaces` and of the settings.
pub(crate) const UNITS: [(Model, &str); 2] = [(Model::ChannelStrip, "strip"), (Model::Fader, "fader")];

/// What a meter shows with no source for it: nothing lit.
const SILENCE: f64 = -120.0;

/// The surfaces of both units.
pub(crate) struct Session {
    pub surfaces: [Surface; 2],
}

impl Session {
    pub fn new() -> Session {
        Session { surfaces: UNITS.map(|(model, _)| Surface::new(model)) }
    }

    /// Takes one message of a unit and writes its parameters. A select key moves the selection of the other unit too.
    pub fn receive(&mut self, unit: usize, message: &[u8], tap: &dyn Tap, write: &mut dyn FnMut(Write)) {
        let before = self.surfaces[unit].selected();
        for change in self.surfaces[unit].receive(message, tap) {
            write(change);
        }
        let selected = self.surfaces[unit].selected();
        if selected != before {
            self.surfaces[1 - unit].select(selected);
        }
    }
}

/// Makes what a surface reads of a parameter from its value and kind. None: no value yet, or nothing for a control.
pub(crate) fn reading(value: &Json, kind: &wbs_plugin::params::Kind) -> Option<Reading> {
    use wbs_plugin::params::Kind;
    match kind {
        Kind::Bool => Some(Reading { value: Value::Switch(value.as_bool()?), range: None, unit: "", step: 0.0 }),
        Kind::Number { min, max, unit, step } => Some(Reading { value: Value::Number(value.as_f64()?), range: Some((*min, *max)), unit, step: *step }),
        _ => None,
    }
}

/// Gives the JSON (JavaScript Object Notation) value of a write.
pub(crate) fn json_of(value: Value) -> Json {
    match value {
        Value::Number(number) => json!(number),
        Value::Switch(state) => json!(state),
    }
}

/// The Tap inside the host, for one turn of the worker: GET /api/faders and /api/racks are each asked at most once.
pub(crate) struct Host {
    faders: OnceCell<Json>,
    racks: OnceCell<Json>,
    ask: fn(&str) -> Json,
}

impl Host {
    /// `ask` gives the JSON of a GET path of the Tap.
    pub fn new(ask: fn(&str) -> Json) -> Host {
        Host { faders: OnceCell::new(), racks: OnceCell::new(), ask }
    }

    fn channel(&self, channel: usize) -> &Json {
        &self.faders.get_or_init(|| (self.ask)("/api/faders"))["channels"][channel.wrapping_sub(1)]
    }
}

/// Gives the two highest sides of a list of peaks (one side: both the same; no list: silence).
fn sides(peaks: &Json) -> [f64; 2] {
    let left = peaks[0].as_f64().unwrap_or(SILENCE);
    [left, peaks[1].as_f64().unwrap_or(left)]
}

impl Tap for Host {
    fn read(&self, path: &str) -> Option<Reading> {
        let entry = wbs_plugin::params::find(path)?;
        reading(&entry.value, &entry.param.kind)
    }

    fn modules(&self, channel: usize) -> Modules {
        let named = |name: &str| self.channel(channel)[name].as_str().unwrap_or_default().to_string();
        Modules { equalizer: named("filt_module"), compressor: named("comp_module") }
    }

    /// Input: the channel's peaks. Output: after the last insert that is in (the compressor, else the equaliser); with
    /// none in there is no such meter, and it stays dark.
    fn meters(&self, channel: usize) -> Option<Meters> {
        let strip = self.channel(channel);
        if strip.is_null() {
            return None;
        }
        let racks = self.racks.get_or_init(|| (self.ask)("/api/racks"));
        let rack = |name: &str| &racks["racks"][strip[name].as_str().unwrap_or_default()];
        let inserted = |switch: &str| strip[switch].as_bool().unwrap_or(false);
        let output = if inserted("comp") {
            sides(&rack("comp_module")["out_dbfs"])
        } else if inserted("filt") {
            sides(&rack("filt_module")["out_dbfs"])
        } else {
            [SILENCE; 2]
        };
        let gain_reduction = if inserted("comp") { rack("comp_module")["meters"]["comp_gr_db"].as_f64().unwrap_or(0.0) } else { 0.0 };
        Some(Meters { input: sides(&strip["dbfs"]), output, gain_reduction })
    }
}
