// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Pelco-D: the 7-byte frames of the older heads (RS-485, or a serial-to-IP box on TCP).
//!
//! Why a separate file: the frame is one job; the driver sends it, the tests pin it.
//!
//! A frame: `FF addr cmd1 cmd2 data1 data2 sum`, sum = (addr + cmd1 + cmd2 + data1 + data2) mod 256. Pelco-D has
//! velocity only (no absolute position): the engine moves these heads by speed and by their own presets.

/// The fastest pan / tilt speed (0x3F; 0xFF is "turbo", not used).
pub const SPEED_MAX: u8 = 0x3F;

/// Makes a frame for camera `addr`. Why: every command goes through it, so the checksum is never wrong.
pub fn frame(addr: u8, cmd1: u8, cmd2: u8, d1: u8, d2: u8) -> [u8; 7] {
    let sum = (addr as u16 + cmd1 as u16 + cmd2 as u16 + d1 as u16 + d2 as u16) as u8;
    [0xFF, addr, cmd1, cmd2, d1, d2, sum]
}

/// Pan (+ = right) and tilt (+ = up) at signed speeds, with zoom (+ = tele) and focus (+ = far) as on / off bits.
/// Why: the stick, the ZOOM rocker and a focus nudge are one frame on Pelco-D.
pub fn drive(addr: u8, pan: f64, tilt: f64, zoom: f64, focus: f64) -> [u8; 7] {
    let sp = |v: f64| ((v.abs().min(1.0) * SPEED_MAX as f64).round() as u8).min(SPEED_MAX);
    let mut c2 = 0u8;
    let mut c1 = 0u8;
    if pan > 0.02 { c2 |= 0x02 } else if pan < -0.02 { c2 |= 0x04 }
    if tilt > 0.02 { c2 |= 0x08 } else if tilt < -0.02 { c2 |= 0x10 }
    if zoom > 0.02 { c2 |= 0x20 } else if zoom < -0.02 { c2 |= 0x40 }
    // focus far is bit 7 of cmd2, focus near bit 0 of cmd1
    if focus > 0.02 { c2 |= 0x80 } else if focus < -0.02 { c1 |= 0x01 }
    frame(addr, c1, c2, sp(pan), sp(tilt))
}

/// Stop every axis. Why: STOP, and the stick let go.
pub fn stop(addr: u8) -> [u8; 7] {
    frame(addr, 0, 0, 0, 0)
}

/// Iris open (+) or close (−) while sent. Why: Pelco-D has no iris position; the knob nudges.
pub fn iris(addr: u8, dir: i8) -> [u8; 7] {
    frame(addr, if dir > 0 { 0x02 } else if dir < 0 { 0x04 } else { 0 }, 0, 0, 0)
}

/// Set (`set`) or go to preset `k` (1-based on the wire). Why: the PRESETS keys on a Pelco-D head.
pub fn preset(addr: u8, set: bool, k: u8) -> [u8; 7] {
    frame(addr, 0, if set { 0x03 } else { 0x07 }, 0, k)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checksum is the byte sum of address … data2, without the sync byte.
    #[test]
    fn checksum() {
        assert_eq!(stop(1), [0xFF, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01]);
        let f = drive(1, 1.0, 0.0, 0.0, 0.0);
        assert_eq!(f, [0xFF, 0x01, 0x00, 0x02, 0x3F, 0x00, 0x42]);
        let f = drive(2, -0.5, 1.0, 1.0, 0.0);
        assert_eq!(f[3], 0x04 | 0x08 | 0x20);
        assert_eq!(f[6], (2u16 + 0x2C + 0x20 + 0x3F) as u8);
        assert_eq!(preset(1, false, 3), [0xFF, 0x01, 0x00, 0x07, 0x00, 0x03, 0x0B]);
        assert_eq!(drive(1, 0.0, 0.0, 0.0, -1.0)[2], 0x01);
    }
}
