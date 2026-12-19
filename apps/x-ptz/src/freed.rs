// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! FreeD in: the D1 position message a robotic head, pedestal or tracking system sends over UDP.
//!
//! Why a separate file: the message is one job. The engine reads it for position read-back (pan, tilt, zoom, focus,
//! and the pedestal's height and the track's X for PED / DOLLY, #192). PTZ never sends FreeD.
//!
//! D1 is 29 bytes: D1, camera id, pan, tilt, roll (24-bit signed, 1/32768 degree), X, Y, Z (24-bit signed, 1/64 mm),
//! zoom, focus (24-bit raw counts), two spare bytes, and a checksum = (0x40 − the sum of the 28 bytes before) mod 256.

/// One D1 message, in degrees, millimetres and raw lens counts. Why: the engine keeps it per camera.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub id: u8,
    pub pan: f64,
    pub tilt: f64,
    pub roll: f64,
    pub x_mm: f64,
    pub y_mm: f64,
    pub z_mm: f64,
    pub zoom: u32,
    pub focus: u32,
}

/// The length of a D1 message.
pub const LEN: usize = 29;

/// Reads a signed 24-bit big-endian value.
fn s24(b: &[u8]) -> i32 {
    let v = ((b[0] as i32) << 16) | ((b[1] as i32) << 8) | b[2] as i32;
    (v << 8) >> 8
}

/// Reads an unsigned 24-bit big-endian value.
fn u24(b: &[u8]) -> u32 {
    ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32
}

/// Writes a 24-bit big-endian value. Why: the simulator and the tests make D1 messages.
fn put24(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
}

/// The checksum of the 28 bytes before it. Why: parse refuses a message whose sum is wrong.
fn sum(b: &[u8]) -> u8 {
    0x40u8.wrapping_sub(b.iter().fold(0u8, |a, x| a.wrapping_add(*x)))
}

/// Reads a D1 message. None: not D1, too short, or a bad checksum. Why: the FreeD listener calls it for each datagram.
pub fn parse(d: &[u8]) -> Option<Pose> {
    if d.len() < LEN || d[0] != 0xD1 || sum(&d[..LEN - 1]) != d[LEN - 1] {
        return None;
    }
    let deg = |o: usize| s24(&d[o..o + 3]) as f64 / 32768.0;
    let mm = |o: usize| s24(&d[o..o + 3]) as f64 / 64.0;
    Some(Pose {
        id: d[1],
        pan: deg(2),
        tilt: deg(5),
        roll: deg(8),
        x_mm: mm(11),
        y_mm: mm(14),
        z_mm: mm(17),
        zoom: u24(&d[20..23]),
        focus: u24(&d[23..26]),
    })
}

/// Makes a D1 message. Why: the simulator sends it, and the tests check parse against it.
pub fn make(p: &Pose) -> Vec<u8> {
    let mut v = vec![0xD1, p.id];
    for a in [p.pan, p.tilt, p.roll] {
        put24(&mut v, (a * 32768.0).round() as i32);
    }
    for m in [p.x_mm, p.y_mm, p.z_mm] {
        put24(&mut v, (m * 64.0).round() as i32);
    }
    put24(&mut v, p.zoom as i32);
    put24(&mut v, p.focus as i32);
    v.extend_from_slice(&[0, 0]);
    let s = sum(&v);
    v.push(s);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message made is read back the same; a changed byte is refused.
    #[test]
    fn round_trip_and_checksum() {
        let p = Pose { id: 3, pan: -45.5, tilt: 12.25, roll: 0.0, x_mm: 1500.0, y_mm: -20.0, z_mm: 1320.5, zoom: 4000, focus: 900 };
        let mut d = make(&p);
        assert_eq!(d.len(), LEN);
        assert_eq!(parse(&d), Some(p));
        d[5] ^= 1;
        assert_eq!(parse(&d), None);
        assert_eq!(parse(&[0xD1; 10]), None);
    }
}
