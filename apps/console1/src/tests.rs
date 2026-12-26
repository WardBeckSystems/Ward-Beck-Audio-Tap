// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The surface against a stand-in for the Tap: no MIDI (Musical Instrument Digital Interface) port and no unit.

use super::*;
use std::collections::BTreeMap;

/// The stand-in: parameters in a map, and the channel modules that Faders gives.
struct Stand {
    parameters: BTreeMap<String, Reading>,
    meters: Option<Meters>,
}

impl Stand {
    /// Makes 30 channels; channel 1 has an M462B and an M466, channel 2 an M462A, channel 3 an M462.
    fn new() -> Stand {
        let mut stand = Stand { parameters: BTreeMap::new(), meters: None };
        for channel in 1..=30 {
            stand.number(&format!("faders/{channel}/level"), 0.0, (-80.0, 15.0), "dB", 0.1);
            stand.number(&format!("faders/{channel}/pan"), 0.0, (-1.0, 1.0), "", 0.01);
            stand.number(&format!("faders/{channel}/sens"), 0.0, (-20.0, 20.0), "dB", 0.1);
            stand.switch(&format!("faders/{channel}/on"), true);
            stand.switch(&format!("faders/{channel}/solo"), false);
        }
        for channel in 1..=30 {
            // as the FADERS bucket starts: the equaliser insert in, the compressor insert out
            stand.switch(&format!("faders/{channel}/filt"), true);
            stand.switch(&format!("faders/{channel}/comp"), false);
        }
        stand.number("racks/m462b-11/lf_hz", 80.0, (30.0, 400.0), "Hz", 1.0);
        stand.number("racks/m462b-11/lf_gain_db", 0.0, (-14.0, 14.0), "dB", 0.1);
        stand.number("racks/m466/comp_thld_db", -10.0, (-20.0, 0.0), "dB", 0.1);
        stand.switch("racks/m462a-11/lf_150", false);
        stand.switch("racks/m462-11/mf_q_high", true);
        stand
    }
    fn number(&mut self, path: &str, value: f64, range: (f64, f64), unit: &'static str, step: f64) {
        self.parameters.insert(path.into(), Reading { value: Value::Number(value), range: Some(range), unit, step });
    }
    fn switch(&mut self, path: &str, value: bool) {
        self.parameters.insert(path.into(), Reading { value: Value::Switch(value), range: None, unit: "", step: 0.0 });
    }
    /// Writes as the registry does: a number is rounded to its step (step 1 or more) and to 0.01.
    fn write(&mut self, writes: &[Write]) {
        for write in writes {
            let reading = self.parameters.get_mut(&write.path).unwrap_or_else(|| panic!("no {}", write.path));
            reading.value = match (reading.value, write.value) {
                (Value::Number(_), Value::Number(number)) if reading.step >= 1.0 => Value::Number(number.round()),
                (Value::Number(_), Value::Number(number)) => Value::Number((number * 100.0).round() / 100.0),
                // a switch on a knob: the registry takes the number as true or false
                (Value::Switch(_), Value::Number(number)) => Value::Switch(number >= 64.0),
                (_, value) => value,
            };
        }
    }
    fn value(&self, path: &str) -> Value {
        self.parameters[path].value
    }
}

impl Tap for Stand {
    fn read(&self, path: &str) -> Option<Reading> {
        self.parameters.get(path).cloned()
    }
    fn modules(&self, channel: usize) -> Modules {
        let equalizer = ["M462B.11", "M462A.11", "M462.11"].get(channel - 1).map_or("", |module| module);
        Modules { equalizer: equalizer.into(), compressor: if channel == 1 { "M466".into() } else { String::new() } }
    }
    fn meters(&self, _channel: usize) -> Option<Meters> {
        self.meters
    }
}

/// Sends one controller value, writes what comes of it, and gives the feedback.
fn turn(surface: &mut Surface, stand: &mut Stand, controller: u8, value: u8) -> Vec<[u8; 3]> {
    let writes = surface.receive(&[0xB0, controller, value], stand);
    stand.write(&writes);
    surface.feedback(stand)
}

/// Gives the value that the feedback sent for a controller number.
fn sent(messages: &[[u8; 3]], controller: u8) -> Option<u8> {
    messages.iter().find(|message| message[1] == controller).map(|message| message[2])
}

#[test]
fn nothing_is_selected_at_the_start_and_nothing_is_written() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    assert!(surface.feedback(&stand).iter().all(|message| message[2] == 0), "all dark");
    for controller in 0..128 {
        if !(21..=40).contains(&controller) {
            assert_eq!(surface.receive(&[0xB0, controller, 100], &stand), Vec::new(), "controller {controller}");
        }
    }
    turn(&mut surface, &mut stand, 91, 127);
    assert_eq!(stand.value("racks/m462b-11/lf_gain_db"), Value::Number(0.0));
}

#[test]
fn selecting_a_track_moves_the_rings_to_that_channel() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    surface.feedback(&stand);
    let messages = turn(&mut surface, &mut stand, 21, 127);
    assert_eq!(surface.selected(), Some(1));
    assert_eq!(sent(&messages, 21), None, "the key lit itself");
    assert_eq!(sent(&messages, 10), Some(64), "pan in the middle");
    assert_eq!(sent(&messages, 91), Some(64), "low gain at 0 dB");
    assert_eq!(sent(&messages, 92), Some(48), "80 Hz of 30 … 400, logarithmic");
    assert_eq!(sent(&messages, 80), Some(127), "equaliser in");
    let messages = turn(&mut surface, &mut stand, 22, 127);
    assert_eq!((sent(&messages, 21), sent(&messages, 91)), (Some(0), Some(0)), "channel 2 has no value there: dark");
    assert_eq!(sent(&messages, 80), Some(127), "channel 2 has its equaliser insert in too");
}

#[test]
fn a_knob_writes_its_parameter_and_is_not_moved_back() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    turn(&mut surface, &mut stand, 21, 127);
    for value in 0..=127 {
        for (controller, path) in [(91, "racks/m462b-11/lf_gain_db"), (92, "racks/m462b-11/lf_hz"), (47, "racks/m466/comp_thld_db")] {
            let messages = turn(&mut surface, &mut stand, controller, value);
            assert_eq!(sent(&messages, controller), None, "{path} at {value}: {:?}", stand.value(path));
        }
    }
    assert_eq!(stand.value("racks/m462b-11/lf_gain_db"), Value::Number(14.0));
    assert_eq!(stand.value("racks/m462b-11/lf_hz"), Value::Number(400.0));
    assert_eq!(stand.value("racks/m466/comp_thld_db"), Value::Number(0.0));
    turn(&mut surface, &mut stand, 91, 64);
    assert_eq!(stand.value("racks/m462b-11/lf_gain_db"), Value::Number(0.0), "the detent");
    // a change from another protocol moves the ring, one time
    stand.write(&[Write { path: "racks/m462b-11/lf_gain_db".into(), value: Value::Number(-14.0) }]);
    assert_eq!(surface.feedback(&stand), vec![[0xB0, 91, 0]]);
    assert_eq!(surface.feedback(&stand), Vec::<[u8; 3]>::new());
}

#[test]
fn mute_is_the_channel_off_and_two_position_controls_work_from_knobs() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    turn(&mut surface, &mut stand, 21, 127);
    turn(&mut surface, &mut stand, 12, 127);
    assert_eq!(stand.value("faders/1/on"), Value::Switch(false));
    turn(&mut surface, &mut stand, 12, 0);
    assert_eq!(stand.value("faders/1/on"), Value::Switch(true));
    surface.select(Some(2));
    surface.feedback(&stand);
    let writes = surface.receive(&[0xB0, 92, 100], &stand);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].path, "racks/m462a-11/lf_150");
    surface.select(Some(3));
    let messages = surface.feedback(&stand);
    assert_eq!(sent(&messages, 87), Some(127), "M462: the Q switch of the middle band");
}

#[test]
fn the_equaliser_and_compressor_keys_switch_the_inserts_of_the_channel() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    let messages = turn(&mut surface, &mut stand, 21, 127);
    assert_eq!((sent(&messages, 80), sent(&messages, 46)), (Some(127), Some(0)), "equaliser insert in, compressor insert out");
    turn(&mut surface, &mut stand, 80, 0);
    turn(&mut surface, &mut stand, 46, 127);
    assert_eq!((stand.value("faders/1/filt"), stand.value("faders/1/comp")), (Value::Switch(false), Value::Switch(true)));
    // a change from the console moves the lamp
    stand.write(&[Write { path: "faders/1/filt".into(), value: Value::Switch(true) }]);
    assert_eq!(surface.feedback(&stand), vec![[0xB0, 80, 127]]);
    // a channel with no module yet: the keys work, the knobs are dark
    surface.select(Some(4));
    surface.feedback(&stand);
    let writes = surface.receive(&[0xB0, 46, 127], &stand);
    assert_eq!(writes, vec![Write { path: "faders/4/comp".into(), value: Value::Switch(true) }]);
    assert_eq!(surface.receive(&[0xB0, 47, 127], &stand), Vec::new());
}

#[test]
fn pages_reach_the_channels_that_exist() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    turn(&mut surface, &mut stand, 96, 127);
    turn(&mut surface, &mut stand, 21, 127);
    assert_eq!(surface.selected(), Some(21));
    turn(&mut surface, &mut stand, 40, 127);
    assert_eq!(surface.selected(), Some(21), "there is no channel 40");
    turn(&mut surface, &mut stand, 96, 127);
    turn(&mut surface, &mut stand, 21, 127);
    assert_eq!(surface.selected(), Some(21), "there is no third page");
}

#[test]
fn meters_follow_the_measured_scale() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::ChannelStrip);
    stand.meters = Some(Meters { input: [0.0, -60.0], output: [6.0, -120.0], gain_reduction: 0.0 });
    let messages = turn(&mut surface, &mut stand, 21, 127);
    assert_eq!([110, 111, 112, 113, 115].map(|controller| sent(&messages, controller)), [Some(99), Some(0), Some(123), Some(0), Some(127)]);
}

#[test]
fn fader_unit_moves_levels_and_holds_the_motor_while_touched() {
    let mut stand = Stand::new();
    let mut surface = Surface::new(Model::Fader);
    let messages = surface.feedback(&stand);
    let zero = scale::encode(0.0, (-80.0, 15.0), "dB");
    assert_eq!((sent(&messages, 100), sent(&messages, 118)), (Some(zero), Some(zero)));
    turn(&mut surface, &mut stand, 10, 127);
    stand.write(&[Write { path: "faders/1/level".into(), value: Value::Number(-80.0) }]);
    assert_eq!(sent(&surface.feedback(&stand), 100), None, "touched: the motor stays still");
    assert_eq!(sent(&turn(&mut surface, &mut stand, 10, 0), 100), Some(0));
    turn(&mut surface, &mut stand, 118, 127);
    assert_eq!(stand.value("faders/10/level"), Value::Number(15.0));
    // MUTE of channel 2: a press changes the state, its lamp is lit while the channel is off
    let messages = turn(&mut surface, &mut stand, 59, 127);
    assert_eq!((stand.value("faders/2/on"), sent(&messages, 59)), (Value::Switch(false), Some(127)));
    turn(&mut surface, &mut stand, 32, 127);
    turn(&mut surface, &mut stand, 100, 0);
    assert_eq!(stand.value("faders/11/level"), Value::Number(-80.0), "the second page");
}

#[test]
fn a_select_key_moves_both_units_and_knobs_write_to_the_selected_channel() {
    let stand = Stand::new();
    let mut session = crate::session::Session::new();
    let mut writes = Vec::new();
    session.receive(1, &[0xB0, 58, 127], &stand, &mut |write| writes.push(write));
    assert_eq!((session.surfaces[0].selected(), session.surfaces[1].selected(), writes.len()), (Some(2), Some(2), 0));
    session.receive(0, &[0xB0, 7, 127], &stand, &mut |write| writes.push(write));
    assert_eq!(writes.iter().map(|write| write.path.as_str()).collect::<Vec<_>>(), ["faders/2/level"]);
}

#[test]
fn the_registry_and_the_faders_are_read_as_the_surface_needs_them() {
    use wbs_plugin::params::Kind;
    use serde_json::{json, Value as Json};
    let number = Kind::Number { min: -14.0, max: 14.0, unit: "dB", step: 0.1 };
    assert_eq!(crate::session::reading(&json!(2.5), &number).map(|reading| (reading.value, reading.range)), Some((Value::Number(2.5), Some((-14.0, 14.0)))));
    assert!(crate::session::reading(&Json::Null, &number).is_none(), "not read yet: dark");
    assert!(crate::session::reading(&json!("x"), &Kind::Text).is_none());
    fn ask(path: &str) -> serde_json::Value {
        match path {
            "/api/faders" => serde_json::json!({"channels": [{"filt_module": "M462B.11", "comp_module": "M466", "filt": true, "comp": true, "dbfs": [-6.0]}]}),
            _ => serde_json::json!({"racks": {"M466": {"out_dbfs": [-12.0, -24.0], "meters": {"comp_gr_db": 4.0}}}}),
        }
    }
    let host = crate::session::Host::new(ask);
    assert_eq!(host.modules(1).equalizer, "M462B.11");
    let meters = host.meters(1).expect("meters");
    assert_eq!((meters.input, meters.output, meters.gain_reduction), ([-6.0, -6.0], [-12.0, -24.0], 4.0));
    assert!(host.meters(2).is_none(), "no channel 2");
}
