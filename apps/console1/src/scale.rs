// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The values: 7-bit controller values (0 to 127) to parameter values and back, and the meter scales.
//!
//! Why a separate file: the arithmetic is one job, with no knowledge of channels or controls.
//!
//! - Frequencies and times move logarithmically, all else linearly over the parameter's range.
//! - A range that is the same on both sides of zero (gain, pan) has its zero exactly at 64.

use crate::Value;

/// Tells if a range moves logarithmically.
fn logarithmic(lowest: f64, unit: &str) -> bool {
    lowest > 0.0 && matches!(unit, "Hz" | "ms" | "s")
}

/// Gives the parameter value of a controller value.
pub(crate) fn decode(controller_value: u8, (lowest, highest): (f64, f64), unit: &str) -> f64 {
    let position = f64::from(controller_value);
    if lowest == -highest {
        let side = if controller_value < 64 { 64.0 } else { 63.0 };
        return (position - 64.0) / side * highest;
    }
    let fraction = position / 127.0;
    if logarithmic(lowest, unit) {
        lowest * (highest / lowest).powf(fraction)
    } else {
        lowest + (highest - lowest) * fraction
    }
}

/// Gives the controller value of a parameter value.
pub(crate) fn encode(value: f64, (lowest, highest): (f64, f64), unit: &str) -> u8 {
    let value = value.clamp(lowest, highest);
    let position = if lowest == -highest {
        64.0 + value / highest * if value < 0.0 { 64.0 } else { 63.0 }
    } else if logarithmic(lowest, unit) {
        (value / lowest).ln() / (highest / lowest).ln() * 127.0
    } else {
        (value - lowest) / (highest - lowest) * 127.0
    };
    position.round().clamp(0.0, 127.0) as u8
}

/// Tells if the parameter has the value that was written, within the rounding of its step and of the registry (0.01).
pub(crate) fn same(written: Value, now: Value, step: f64) -> bool {
    match (written, now) {
        (Value::Number(written), Value::Number(now)) => (written - now).abs() <= if step >= 1.0 { 0.5 } else { 0.006 },
        // a two-position control that a knob wrote as a switch
        (written, now) => written == now,
    }
}

/// The level meter of the Console 1: the controller values at its printed marks (decibels, value), measured on a Mark II.
const LEVEL_MARKS: [(f64, f64); 6] = [(-60.0, 0.0), (-24.0, 33.0), (-12.0, 56.0), (-6.0, 80.0), (0.0, 103.0), (6.0, 127.0)];

/// Gives the controller value of a level. It is 4 less than the mark, the middle of the lamp (a value exactly on a mark
/// lights one lamp too many).
pub fn level_meter(level: f64) -> u8 {
    let value = LEVEL_MARKS.windows(2).find(|pair| level < pair[1].0).map_or(127.0, |pair| {
        let ((low_level, low_value), (high_level, high_value)) = (pair[0], pair[1]);
        low_value + (level.max(low_level) - low_level) / (high_level - low_level) * (high_value - low_value)
    });
    (value - 4.0).round().clamp(0.0, 127.0) as u8
}

/// Gives the controller value of the compressor meter: 0 decibels of gain reduction at the right end (127), 20 decibels at the left.
/// The places of the printed marks between them are not known: linear until measured on a unit.
pub fn compressor_meter(gain_reduction: f64) -> u8 {
    (127.0 * (1.0 - gain_reduction.abs().min(20.0) / 20.0)).round() as u8
}
