// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Pelco-D: the 7-byte frames of the older heads (RS-485, or a serial-to-IP box on TCP (Transmission Control Protocol)).
//!
//! Why a separate file: the frame is one job; the driver sends it, the tests pin it.
//!
//! A frame: `FF address command_1 command_2 data_1 data_2 sum`, sum = `(address + command_1 + command_2 + data_1 + data_2)` modulo 256. Pelco-D has
//! velocity only (no absolute position): the engine moves these heads by speed and by their own presets.

/// The fastest pan / tilt speed (0x3F; 0xFF is "turbo", not used).
pub const SPEED_MAXIMUM: u8 = 0x3F;

/// Makes a frame for camera `address`. Why: every command goes through it, so the checksum is never wrong.
pub fn frame(address: u8, command_1: u8, command_2: u8, data_1: u8, data_2: u8) -> [u8; 7] {
    let sum = (address as u16 + command_1 as u16 + command_2 as u16 + data_1 as u16 + data_2 as u16) as u8;
    [0xFF, address, command_1, command_2, data_1, data_2, sum]
}

/// Pan (+ = right) and tilt (+ = up) at signed speeds, with zoom (+ = tele) and focus (+ = far) as on / off bits.
/// Why: the stick, the ZOOM rocker and a focus nudge are one frame on Pelco-D.
pub fn drive(address: u8, pan: f64, tilt: f64, zoom: f64, focus: f64) -> [u8; 7] {
    let speed_byte = |speed: f64| ((speed.abs().min(1.0) * SPEED_MAXIMUM as f64).round() as u8).min(SPEED_MAXIMUM);
    let mut command_2 = 0u8;
    let mut command_1 = 0u8;
    if pan > 0.02 { command_2 |= 0x02 } else if pan < -0.02 { command_2 |= 0x04 }
    if tilt > 0.02 { command_2 |= 0x08 } else if tilt < -0.02 { command_2 |= 0x10 }
    if zoom > 0.02 { command_2 |= 0x20 } else if zoom < -0.02 { command_2 |= 0x40 }
    // focus far is bit 7 of command 2, focus near bit 0 of command 1
    if focus > 0.02 { command_2 |= 0x80 } else if focus < -0.02 { command_1 |= 0x01 }
    frame(address, command_1, command_2, speed_byte(pan), speed_byte(tilt))
}

/// Stop every axis. Why: STOP, and the stick let go.
pub fn stop(address: u8) -> [u8; 7] {
    frame(address, 0, 0, 0, 0)
}

/// Iris open (+) or close (−) while sent. Why: Pelco-D has no iris position; the knob nudges.
pub fn iris(address: u8, direction: i8) -> [u8; 7] {
    frame(address, if direction > 0 { 0x02 } else if direction < 0 { 0x04 } else { 0 }, 0, 0, 0)
}

/// Set (`set`) or go to preset `number` (1-based on the wire). Why: the PRESETS keys on a Pelco-D head.
pub fn preset(address: u8, set: bool, number: u8) -> [u8; 7] {
    frame(address, 0, if set { 0x03 } else { 0x07 }, 0, number)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checksum is the byte sum of address … data2, without the sync byte.
    #[test]
    fn checksum() {
        assert_eq!(stop(1), [0xFF, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01]);
        let frame = drive(1, 1.0, 0.0, 0.0, 0.0);
        assert_eq!(frame, [0xFF, 0x01, 0x00, 0x02, 0x3F, 0x00, 0x42]);
        let frame = drive(2, -0.5, 1.0, 1.0, 0.0);
        assert_eq!(frame[3], 0x04 | 0x08 | 0x20);
        assert_eq!(frame[6], (2u16 + 0x2C + 0x20 + 0x3F) as u8);
        assert_eq!(preset(1, false, 3), [0xFF, 0x01, 0x00, 0x07, 0x00, 0x03, 0x0B]);
        assert_eq!(drive(1, 0.0, 0.0, 0.0, -1.0)[2], 0x01);
    }
}
