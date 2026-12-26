// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The controller numbers of the two units and their targets (the sources are named in lib.rs).
//!
//! Why a separate file: a capture from a unit corrects numbers here and nowhere else.
//!
//! The equaliser key (80) and the compressor key (46) switch the channel's inserts, `faders/N/filt` and `faders/N/comp` (the
//! owner's choice, XTM.WBSps.ca#258; the states are drawn in docs/CONSOLE1.md). The knobs move the controls of the module
//! in each insert.
//!
//! Console 1 controls with no target on a Tap channel, so they stay dark: low cut (103) and high cut (105): a channel
//! has no filter insert; filters to compressor (61), order (14) and external sidechain (17): no such setting; phase
//! (108); preset (58); the shape section (53 to 57, 59) and its meter (114): a channel has no gate insert; parallel mix
//! (50) and character (18): the compressor has no such control.

use crate::{scale, Meters, Model, Modules};

/// A key or touch sensor that changes the surface itself.
pub(crate) enum Action {
    /// select key number (from 0) of the page
    Select(usize),
    /// next page (true) or the page before
    Page(bool),
    /// the touch sensor of fader number (from 0)
    Touch(usize),
}

/// How a control moves its target.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    /// a knob or fader over the parameter's range (a switch: its upper half is on)
    Range,
    /// a key that holds its own state (Console 1: 127 and 0 in turn)
    Key { inverted: bool },
    /// a key that only says that it was pressed (Console 1 Fader)
    Press,
}

/// One control and its parameter.
pub(crate) struct Control {
    pub path: String,
    pub target: Target,
}

const METERS: [u8; 5] = [110, 111, 112, 113, 115];

/// Gives the surface action of a controller number.
pub(crate) fn action(model: Model, controller: u8) -> Option<Action> {
    match (model, controller) {
        (Model::ChannelStrip, 21..=40) => Some(Action::Select(usize::from(controller - 21))),
        (Model::ChannelStrip, 96) => Some(Action::Page(true)),
        (Model::ChannelStrip, 97) => Some(Action::Page(false)),
        // select keys 61, 58 … 34: every third number, downwards
        (Model::Fader, 34..=61) if (61 - controller).is_multiple_of(3) => Some(Action::Select(usize::from((61 - controller) / 3))),
        (Model::Fader, 32) => Some(Action::Page(true)),
        (Model::Fader, 33) => Some(Action::Page(false)),
        (Model::Fader, 1..=10) => Some(Action::Touch(usize::from(10 - controller))),
        _ => None,
    }
}

/// Gives the fader (from 0) that a controller number moves: 100, 102 … 118.
pub(crate) fn fader_of(model: Model, controller: u8) -> Option<usize> {
    (model == Model::Fader && (100..=118).contains(&controller) && controller.is_multiple_of(2)).then(|| usize::from((controller - 100) / 2))
}

/// Tells if a controller number is a knob, key or fader that shows a value, on some channel.
pub(crate) fn has_control(model: Model, controller: u8) -> bool {
    match model {
        Model::ChannelStrip => !METERS.contains(&controller) && matches!(controller, 7 | 10 | 12 | 13 | 15 | 46..=51 | 80 | 82 | 83 | 85..=93 | 65 | 107),
        Model::Fader => fader(controller, 0).is_some(),
    }
}

/// Gives the control of the Console 1 Fader. `before`: the number of channels on the pages before this one.
pub(crate) fn fader(controller: u8, before: usize) -> Option<Control> {
    if let Some(fader) = fader_of(Model::Fader, controller) {
        return Some(Control { path: format!("faders/{}/level", before + fader + 1), target: Target::Range });
    }
    // solo 63, 60 … 36; mute 62, 59 … 35
    let (column, name) = match controller {
        36..=63 if (63 - controller).is_multiple_of(3) => ((63 - controller) / 3, "solo"),
        35..=62 if (62 - controller).is_multiple_of(3) => ((62 - controller) / 3, "on"),
        _ => return None,
    };
    Some(Control { path: format!("faders/{}/{name}", before + usize::from(column) + 1), target: Target::Press })
}

/// Gives the control of the Console 1 on a channel, for the modules that the channel holds. None: dark.
pub(crate) fn channel_strip(controller: u8, channel: usize, modules: &Modules) -> Option<Control> {
    let strip = |name: &str, target: Target| Some(Control { path: format!("faders/{channel}/{name}"), target });
    let rack = |module: &str, name: &str, target: Target| {
        (!module.is_empty()).then(|| Control { path: format!("racks/{}/{name}", module.to_ascii_lowercase().replace('.', "-")), target })
    };
    match controller {
        7 => strip("level", Target::Range),
        10 => strip("pan", Target::Range),
        12 => strip("on", Target::Key { inverted: true }),
        46 => strip("comp", Target::Key { inverted: false }),
        80 => strip("filt", Target::Key { inverted: false }),
        13 => strip("solo", Target::Key { inverted: false }),
        107 => strip("sens", Target::Range),
        _ => {
            let equalizer = modules.equalizer.as_str();
            let compressor = modules.compressor.as_str();
            let model = equalizer.split('.').next().unwrap_or_default();
            let knob = |name: &str| rack(equalizer, name, Target::Range);
            let key = |name: &str| rack(equalizer, name, Target::Key { inverted: false });
            if compressor.split('.').next() == Some("M466") {
                match controller {
                    47 => return rack(compressor, "comp_thld_db", Target::Range),
                    48 => return rack(compressor, "comp_rls_s", Target::Range),
                    49 => return rack(compressor, "slope", Target::Range),
                    51 => return rack(compressor, "comp_att_ms", Target::Range),
                    _ => {}
                }
            }
            match (model, controller) {
                ("M462B" | "M462A" | "M462", 91) => knob("lf_gain_db"),
                ("M462B" | "M462A" | "M462", 82) => knob("hf_gain_db"),
                ("M462B" | "M462", 92) => knob("lf_hz"),
                ("M462B" | "M462", 83) => knob("hf_hz"),
                ("M462B", 88) => knob("lmf_gain_db"),
                ("M462B", 89) => knob("lmf_hz"),
                ("M462B", 90) => knob("lmf_q"),
                ("M462B", 85) => knob("hmf_gain_db"),
                ("M462B", 86) => knob("hmf_hz"),
                ("M462B", 87) => knob("hmf_q"),
                // one middle band: it is on the high-mid knobs
                ("M462", 85) => knob("mf_gain_db"),
                ("M462", 86) => knob("mf_hz"),
                ("M462", 87) => knob("mf_q_high"),
                ("M462", 93) => key("lf_bell"),
                ("M462", 65) => key("hf_bell"),
                ("M462A", 85) => knob("mid_gain_db"),
                ("M462A", 86) => knob("mid_hz"),
                ("M462A", 87) => knob("mid_q"),
                // two-position frequencies: 50 or 150 hertz, 3 or 10 kilohertz
                ("M462A", 92) => knob("lf_150"),
                ("M462A", 83) => knob("hf_10k"),
                ("M462A", 93) => key("lf_shelf"),
                ("M462A", 15) => knob("drive_pct"),
                _ => None,
            }
        }
    }
}

/// Gives the meter messages (controller number, value) of the Console 1.
pub(crate) fn meter_values(meters: &Meters) -> [(u8, u8); 5] {
    let values = [
        scale::level_meter(meters.input[0]),
        scale::level_meter(meters.input[1]),
        scale::level_meter(meters.output[0]),
        scale::level_meter(meters.output[1]),
        scale::compressor_meter(meters.gain_reduction),
    ];
    std::array::from_fn(|place| (METERS[place], values[place]))
}
