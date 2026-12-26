// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What an HDR (High Dynamic Range) / SDR (Standard Dynamic Range) converter has to do with the picture it is given
//! (XTM.WBSps.ca#273): convert or bypass, what to warn about, and how long the audio must wait.
//!
//! Why: these rules are the same whichever outside converter is chosen, so they are settled and tested on their own.
//! No converter is driven yet: there is no parameter and no face for it, and the tables, the gain and the knee wait
//! for the converter, which names them.

/// How a picture codes light. Why: it says whether a conversion is needed at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferFunction {
    /// Standard Dynamic Range.
    Sdr,
    /// PQ (Perceptual Quantizer), High Dynamic Range.
    Pq,
    /// HLG (Hybrid Log-Gamma), High Dynamic Range.
    Hlg,
}

impl TransferFunction {
    /// Reads the name a flow gives: the TCS (Transfer Characteristic System) of an SDP (Session Description Protocol)
    /// file, or the `transfer_characteristic` of an NMOS (Networked Media Open Specifications) video flow. Any other
    /// name gives None: it is not guessed.
    pub fn from_name(name: &str) -> Option<TransferFunction> {
        match name {
            "SDR" => Some(TransferFunction::Sdr),
            "PQ" => Some(TransferFunction::Pq),
            "HLG" => Some(TransferFunction::Hlg),
            _ => None,
        }
    }

    /// Tells whether this is one of the High Dynamic Range codings.
    pub fn is_high_dynamic_range(self) -> bool {
        self != TransferFunction::Sdr
    }
}

/// The way the operator asks to convert. Why: the two directions of the face; going up also names the output coding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    HighToStandard,
    StandardToPerceptualQuantizer,
    StandardToHybridLogGamma,
}

impl Direction {
    /// The coding asked for at the output.
    pub fn output(self) -> TransferFunction {
        match self {
            Direction::HighToStandard => TransferFunction::Sdr,
            Direction::StandardToPerceptualQuantizer => TransferFunction::Pq,
            Direction::StandardToHybridLogGamma => TransferFunction::Hlg,
        }
    }
}

/// What the converter is told to do. Why: a conversion run on the wrong input spoils the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Convert,
    Bypass,
}

/// Why the input and the direction disagree. Why: the face lights a warning on each poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// The input is already coded as the output asked for.
    AlreadyConverted,
    /// One High Dynamic Range coding comes in and the other is asked for: neither direction does that.
    OtherHighDynamicRange,
    /// The flow does not say how it is coded, or names a coding that is not known here.
    UnknownInput,
}

/// The action and the warning for one input and one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub action: Action,
    pub warning: Option<Warning>,
}

/// Decides for `input` (None: not known) and `direction`. Only an input that fits the direction is converted.
pub fn decide(input: Option<TransferFunction>, direction: Direction) -> Decision {
    let warning = match input {
        None => Some(Warning::UnknownInput),
        Some(input) if input == direction.output() => Some(Warning::AlreadyConverted),
        Some(input) if input.is_high_dynamic_range() && direction.output().is_high_dynamic_range() => Some(Warning::OtherHighDynamicRange),
        Some(_) => None,
    };
    let action = if warning.is_none() { Action::Convert } else { Action::Bypass };
    Decision { action, warning }
}

/// The audio delay that matches the picture: the latency the converter reports while it converts, else 0. A latency
/// that is not a number, or is below 0, gives 0.
pub fn alignment_milliseconds(action: Action, reported_latency_milliseconds: f64) -> f64 {
    if action == Action::Convert && reported_latency_milliseconds.is_finite() {
        reported_latency_milliseconds.max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTIONS: [Direction; 3] = [Direction::HighToStandard, Direction::StandardToPerceptualQuantizer, Direction::StandardToHybridLogGamma];

    /// Both High Dynamic Range codings go down, and Standard Dynamic Range goes up to either.
    #[test]
    fn both_directions_convert() {
        let convert = Decision { action: Action::Convert, warning: None };
        assert_eq!(decide(Some(TransferFunction::Pq), Direction::HighToStandard), convert);
        assert_eq!(decide(Some(TransferFunction::Hlg), Direction::HighToStandard), convert);
        assert_eq!(decide(Some(TransferFunction::Sdr), Direction::StandardToPerceptualQuantizer), convert);
        assert_eq!(decide(Some(TransferFunction::Sdr), Direction::StandardToHybridLogGamma), convert);
    }

    /// An input that does not fit the direction passes untouched, with the reason.
    #[test]
    fn a_wrong_input_bypasses_and_warns() {
        let bypass = |warning| Decision { action: Action::Bypass, warning: Some(warning) };
        assert_eq!(decide(Some(TransferFunction::Sdr), Direction::HighToStandard), bypass(Warning::AlreadyConverted));
        assert_eq!(decide(Some(TransferFunction::Pq), Direction::StandardToPerceptualQuantizer), bypass(Warning::AlreadyConverted));
        assert_eq!(decide(Some(TransferFunction::Hlg), Direction::StandardToPerceptualQuantizer), bypass(Warning::OtherHighDynamicRange));
        assert_eq!(decide(Some(TransferFunction::Pq), Direction::StandardToHybridLogGamma), bypass(Warning::OtherHighDynamicRange));
        for direction in DIRECTIONS {
            assert_eq!(decide(None, direction), bypass(Warning::UnknownInput));
        }
    }

    /// Only the three names a flow may give are read.
    #[test]
    fn names() {
        assert_eq!(TransferFunction::from_name("SDR"), Some(TransferFunction::Sdr));
        assert_eq!(TransferFunction::from_name("PQ"), Some(TransferFunction::Pq));
        assert_eq!(TransferFunction::from_name("HLG"), Some(TransferFunction::Hlg));
        assert_eq!(TransferFunction::from_name("LINEAR"), None);
        assert_eq!(TransferFunction::from_name(""), None);
    }

    /// The audio waits only while the picture is converted.
    #[test]
    fn audio_delay_follows_the_reported_latency() {
        assert_eq!(alignment_milliseconds(Action::Convert, 40.0), 40.0);
        assert_eq!(alignment_milliseconds(Action::Bypass, 40.0), 0.0);
        assert_eq!(alignment_milliseconds(Action::Convert, -1.0), 0.0);
        assert_eq!(alignment_milliseconds(Action::Convert, f64::NAN), 0.0);
    }
}
