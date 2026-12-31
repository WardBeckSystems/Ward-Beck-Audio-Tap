// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shapes of fades and crossfades.

use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI};

/// How the level moves between silence and full. A shape that this version does not know is refused, not replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// A straight line. In a crossfade the two levels sum to one: right for two pieces with the same sound.
    Linear,
    /// A quarter of a sine. In a crossfade the two powers sum to one: right for two pieces with different sounds.
    EqualPower,
    /// Half a cosine: slow at both ends. In a crossfade the two levels sum to one.
    RaisedCosine,
}

impl Shape {
    /// Gives the level at `part` of the way up, from 0 (silence) to 1 (full).
    pub fn rising(self, part: f64) -> f64 {
        match self {
            Shape::Linear => part,
            Shape::EqualPower => (part * FRAC_PI_2).sin(),
            Shape::RaisedCosine => (1.0 - (part * PI).cos()) / 2.0,
        }
    }

    /// Gives the level of the piece that goes out in a crossfade, where the piece that comes in has `rising(part)`.
    pub fn falling(self, part: f64) -> f64 {
        match self {
            Shape::EqualPower => (part * FRAC_PI_2).cos(),
            Shape::Linear | Shape::RaisedCosine => 1.0 - self.rising(part),
        }
    }
}
