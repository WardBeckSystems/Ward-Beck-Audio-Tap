// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Softube Console 1 (channel strip unit) and Console 1 Fader (ten motor faders), Mark I and II, as a control surface
//! of the Tap (XTM.WBSps.ca#258): which MIDI (Musical Instrument Digital Interface) CC (Control Change) controls which
//! parameter of the registry, and what goes back to the knob rings, key lamps, motor faders and meters.
//!
//! NOT CHECKED AGAINST A UNIT: the surface takes bytes and gives bytes and parameter writes, and it is tested against a
//! stand-in for the Tap. The user picks the port of each unit (GET / POST /api/console1, or the parameters
//! console1/strip/in … console1/fader/out); no port is opened by default.
//!
//! The MIDI layer (MIDI.WBSps.ca) leaves the ports picked here (GET /api/console1/claimed), so that one knob moves one
//! target. A LOGIC program that listens to MIDI still hears them: that is what the program asks for.
//!
//! The controller numbers are interface facts from public sources, none published by Softube (no code is copied):
//! - Console 1 (Mark I and II): Ardour's surface (libs/surfaces/console1), the Reason remote codec
//!   github.com/azimuthsound/reason-remote-softube-console-1, and the Mark II map with hardware measurements in
//!   github.com/Gerk/ground-control docs/console1-mk2-midi.md (meter scale: 0 decibels at 103; absolute values in steps of 3).
//! - Console 1 Fader: one source only, the CSI (Control Surface Integrator) surface file Console1Fader.mst
//!   (github.com/FunkybotsEvilTwin/CSI_Install). Its meters are not known.
//!
//! The units send absolute values, and a value sent back to a knob also sets the knob's own position. Thus the surface
//! does not send a knob its own movement back (the parameter rounds it, and the knob would then stick or jump): it
//! sends only what the hardware does not show, for example a change from another protocol.
//!
//! Nothing is selected at the start, and a control with no target on the selected channel stays dark: there is no
//! fallback to another target.
//!
//! Files:
//! - lib.rs: the surface state: selection, banks, touch and feedback (this file).
//! - map.rs: the controller numbers and their targets.
//! - scale.rs: the values: 7-bit controller values to parameter values and back, and the meter scales.
//! - session.rs: both units together, and the Tap as they read it.
//! - connection.rs: the port choices and the worker.
//! - plugin.rs: the route and the parameters.

mod connection;
mod map;
mod plugin;
mod scale;
mod session;
#[cfg(test)]
mod tests;

pub use plugin::plug;
pub use scale::{compressor_meter, level_meter};

use map::{Action, Control, Target};

/// The unit that is connected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    /// Console 1: the knobs of one channel, twenty select keys.
    ChannelStrip,
    /// Console 1 Fader: ten channels with a motor fader each.
    Fader,
}

impl Model {
    /// Gives the number of channels in one page of select keys.
    pub fn page_size(self) -> usize {
        match self {
            Model::ChannelStrip => 20,
            Model::Fader => 10,
        }
    }
}

/// The value of a parameter.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Value {
    Number(f64),
    Switch(bool),
}

/// A parameter as the registry has it now.
#[derive(Clone, Debug)]
pub struct Reading {
    pub value: Value,
    /// lowest and highest, of a number
    pub range: Option<(f64, f64)>,
    pub unit: &'static str,
    pub step: f64,
}

/// The rack modules of a channel's inserts, as GET /api/faders names them (`filt_module`, `comp_module`).
#[derive(Clone, Default, Debug)]
pub struct Modules {
    pub equalizer: String,
    pub compressor: String,
}

/// The meters of the selected channel, in decibels below full scale, and the compressor's gain reduction in decibels.
#[derive(Clone, Copy, Debug)]
pub struct Meters {
    pub input: [f64; 2],
    pub output: [f64; 2],
    pub gain_reduction: f64,
}

/// What the surface reads from the Tap. Channels count from 1.
pub trait Tap {
    /// Gives the parameter at `path`; None when there is none or its value is not known.
    fn read(&self, path: &str) -> Option<Reading>;
    /// Gives the rack modules of a channel.
    fn modules(&self, channel: usize) -> Modules;
    /// Gives the meters of a channel.
    fn meters(&self, channel: usize) -> Option<Meters>;
}

/// One parameter to write. The caller writes all of them before it asks for feedback.
#[derive(Clone, PartialEq, Debug)]
pub struct Write {
    pub path: String,
    pub value: Value,
}

/// What the hardware shows for one controller number: its value, and the parameter value that the hardware itself asked
/// for (None when the surface sent the value).
#[derive(Clone, Copy)]
struct Shown {
    controller_value: u8,
    written: Option<Value>,
}

/// The state of one connected unit.
pub struct Surface {
    model: Model,
    selected: Option<usize>,
    page: usize,
    shown: [Option<Shown>; 128],
    touched: [bool; 10],
}

impl Surface {
    pub fn new(model: Model) -> Surface {
        Surface { model, selected: None, page: 0, shown: [None; 128], touched: [false; 10] }
    }

    /// Gives the selected channel (from 1).
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Selects a channel, or none. Why: two units (strip and faders) share one selection through their caller.
    pub fn select(&mut self, channel: Option<usize>) {
        if self.selected != channel {
            self.selected = channel;
            self.shown = [None; 128];
        }
    }

    /// Forgets what the hardware shows, so that the next feedback sends everything. Why: the port was opened again.
    pub fn refresh(&mut self) {
        self.shown = [None; 128];
        self.touched = [false; 10];
    }

    /// Takes one MIDI message of the unit and gives the parameters to write.
    pub fn receive(&mut self, message: &[u8], tap: &dyn Tap) -> Vec<Write> {
        // A Control Change on channel 1 is all that these units send in this mode.
        let &[0xB0, controller @ 0..=127, value @ 0..=127] = message else { return Vec::new() };
        match map::action(self.model, controller) {
            Some(Action::Select(key)) => {
                let channel = self.page * self.model.page_size() + key + 1;
                if tap.read(&format!("faders/{channel}/level")).is_some() {
                    self.select(Some(channel));
                }
                // after `select`, which forgets all: the key already shows what it sent
                self.shown[controller as usize] = Some(Shown { controller_value: value, written: None });
                Vec::new()
            }
            Some(Action::Page(forward)) => {
                let page = if forward { self.page + 1 } else { self.page.saturating_sub(1) };
                if tap.read(&format!("faders/{}/level", page * self.model.page_size() + 1)).is_some() {
                    self.page = page;
                    self.shown = [None; 128];
                }
                Vec::new()
            }
            Some(Action::Touch(fader)) => {
                self.touched[fader] = value >= 64;
                Vec::new()
            }
            None => self.turn(controller, value, tap),
        }
    }

    /// Takes a knob, key or fader and gives the write to its target.
    fn turn(&mut self, controller: u8, value: u8, tap: &dyn Tap) -> Vec<Write> {
        let Some(Control { path, target }) = self.control(controller, tap) else { return Vec::new() };
        let Some(reading) = tap.read(&path) else { return Vec::new() };
        let written = match target {
            Target::Range => match (reading.value, reading.range) {
                (Value::Number(_), Some(range)) => Value::Number(scale::decode(value, range, reading.unit)),
                // a two-position control on a knob: its upper half is on
                (Value::Switch(_), _) => Value::Switch(value >= 64),
                (Value::Number(_), None) => return Vec::new(),
            },
            Target::Key { inverted } => Value::Switch((value >= 64) != inverted),
            // A momentary key of the Fader unit: only its press (127) counts, and it changes the state.
            Target::Press => match reading.value {
                Value::Switch(state) if value == 127 => Value::Switch(!state),
                _ => return Vec::new(),
            },
        };
        // The hardware moved itself: remember that, so that feedback does not move it again.
        self.shown[controller as usize] = match target {
            Target::Press => None,
            _ => Some(Shown { controller_value: value, written: Some(written) }),
        };
        vec![Write { path, value: written }]
    }

    /// Gives the target of a controller number on the selected channel or the page.
    fn control(&self, controller: u8, tap: &dyn Tap) -> Option<Control> {
        match self.model {
            Model::ChannelStrip => {
                let channel = self.selected?;
                map::channel_strip(controller, channel, &tap.modules(channel))
            }
            Model::Fader => map::fader(controller, self.page * self.model.page_size()),
        }
    }

    /// Gives the messages that bring the unit up to the Tap: only what changed since the last call.
    pub fn feedback(&mut self, tap: &dyn Tap) -> Vec<[u8; 3]> {
        let mut messages = Vec::new();
        for controller in 0..128u8 {
            if let Some(Action::Select(key)) = map::action(self.model, controller) {
                let lit = self.selected == Some(self.page * self.model.page_size() + key + 1);
                self.send(&mut messages, controller, if lit { 127 } else { 0 });
            } else if map::has_control(self.model, controller) {
                if map::fader_of(self.model, controller).is_some_and(|fader| self.touched[fader]) {
                    continue; // a hand is on the fader: its motor stays still
                }
                self.follow(&mut messages, controller, tap);
            }
        }
        if let (Model::ChannelStrip, Some(channel)) = (self.model, self.selected) {
            if let Some(meters) = tap.meters(channel) {
                for (controller, value) in map::meter_values(&meters) {
                    self.send(&mut messages, controller, value);
                }
            }
        }
        messages
    }

    /// Sends the value of one control's target, unless the hardware already shows it.
    fn follow(&mut self, messages: &mut Vec<[u8; 3]>, controller: u8, tap: &dyn Tap) {
        let found = self.control(controller, tap).and_then(|control| tap.read(&control.path).map(|reading| (control, reading)));
        let Some((control, reading)) = found else {
            self.send(messages, controller, 0); // no target: dark
            return;
        };
        if let Some(Shown { written: Some(written), .. }) = self.shown[controller as usize] {
            if scale::same(written, reading.value, reading.step) {
                return;
            }
        }
        let value = match (control.target, reading.value) {
            (Target::Range, Value::Number(number)) => reading.range.map_or(0, |range| scale::encode(number, range, reading.unit)),
            // a switch on a knob (a two-position frequency or Q)
            (Target::Range, Value::Switch(state)) => if state { 127 } else { 0 },
            (Target::Key { inverted }, Value::Switch(state)) => if state != inverted { 127 } else { 0 },
            // the lamp of a Fader key: MUTE is lit when the channel is off, SOLO when it is on
            (Target::Press, Value::Switch(state)) => {
                let lit = if control.path.ends_with("/on") { !state } else { state };
                if lit { 127 } else { 0 }
            }
            _ => 0,
        };
        self.send(messages, controller, value);
    }

    /// Adds a message when the hardware does not show this value.
    fn send(&mut self, messages: &mut Vec<[u8; 3]>, controller: u8, value: u8) {
        let shown = &mut self.shown[controller as usize];
        if shown.is_none_or(|shown| shown.controller_value != value) {
            messages.push([0xB0, controller, value]);
        }
        *shown = Some(Shown { controller_value: value, written: None });
    }
}
