// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! FreeD in: the D1 position message a robotic head, pedestal or tracking system sends over UDP (User Datagram Protocol).
//!
//! Why a separate file: the message is one job. The engine reads it for position read-back (pan, tilt, zoom, focus,
//! and the pedestal's height and the track's X for `PED` / `DOLLY`, #192). PTZ (Pan-Tilt-Zoom) never sends FreeD.
//!
//! D1 is 29 bytes: D1, camera id, pan, tilt, roll (24-bit signed, 1/32768 degree), X, Y, Z (24-bit signed, 1/64 millimetres),
//! zoom, focus (24-bit raw counts), two spare bytes, and a checksum = (0x40 − the sum of the 28 bytes before) modulo 256.

/// One D1 message, in degrees, millimetres and raw lens counts. Why: the engine keeps it per camera.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub id: u8,
    pub pan: f64,
    pub tilt: f64,
    pub roll: f64,
    pub track_millimetres: f64,
    pub depth_millimetres: f64,
    pub height_millimetres: f64,
    pub zoom: u32,
    pub focus: u32,
}

/// The length of a D1 message.
pub const MESSAGE_LENGTH: usize = 29;

/// Reads a signed 24-bit big-endian value.
fn signed_24(bytes: &[u8]) -> i32 {
    let value = ((bytes[0] as i32) << 16) | ((bytes[1] as i32) << 8) | bytes[2] as i32;
    (value << 8) >> 8
}

/// Reads an unsigned 24-bit big-endian value.
fn unsigned_24(bytes: &[u8]) -> u32 {
    ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32
}

/// Writes a 24-bit big-endian value. Why: the simulator and the tests make D1 messages.
fn put24(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&[(value >> 16) as u8, (value >> 8) as u8, value as u8]);
}

/// The checksum of the 28 bytes before it. Why: parse refuses a message whose sum is wrong.
fn sum(bytes: &[u8]) -> u8 {
    0x40u8.wrapping_sub(bytes.iter().fold(0u8, |total, byte| total.wrapping_add(*byte)))
}

/// Reads a D1 message. None: not D1, too short, or a bad checksum. Why: the FreeD listener calls it for each datagram.
pub fn parse(datagram: &[u8]) -> Option<Pose> {
    if datagram.len() < MESSAGE_LENGTH || datagram[0] != 0xD1 || sum(&datagram[..MESSAGE_LENGTH - 1]) != datagram[MESSAGE_LENGTH - 1] {
        return None;
    }
    let degrees = |offset: usize| signed_24(&datagram[offset..offset + 3]) as f64 / 32768.0;
    let millimetres = |offset: usize| signed_24(&datagram[offset..offset + 3]) as f64 / 64.0;
    Some(Pose {
        id: datagram[1],
        pan: degrees(2),
        tilt: degrees(5),
        roll: degrees(8),
        track_millimetres: millimetres(11),
        depth_millimetres: millimetres(14),
        height_millimetres: millimetres(17),
        zoom: unsigned_24(&datagram[20..23]),
        focus: unsigned_24(&datagram[23..26]),
    })
}

/// Makes a D1 message. Why: the simulator sends it, and the tests check parse against it.
pub fn make(pose: &Pose) -> Vec<u8> {
    let mut message = vec![0xD1, pose.id];
    for angle in [pose.pan, pose.tilt, pose.roll] {
        put24(&mut message, (angle * 32768.0).round() as i32);
    }
    for distance in [pose.track_millimetres, pose.depth_millimetres, pose.height_millimetres] {
        put24(&mut message, (distance * 64.0).round() as i32);
    }
    put24(&mut message, pose.zoom as i32);
    put24(&mut message, pose.focus as i32);
    message.extend_from_slice(&[0, 0]);
    let checksum = sum(&message);
    message.push(checksum);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message made is read back the same; a changed byte is refused.
    #[test]
    fn round_trip_and_checksum() {
        let pose = Pose { id: 3, pan: -45.5, tilt: 12.25, roll: 0.0, track_millimetres: 1500.0, depth_millimetres: -20.0, height_millimetres: 1320.5, zoom: 4000, focus: 900 };
        let mut message = make(&pose);
        assert_eq!(message.len(), MESSAGE_LENGTH);
        assert_eq!(parse(&message), Some(pose));
        message[5] ^= 1;
        assert_eq!(parse(&message), None);
        assert_eq!(parse(&[0xD1; 10]), None);
    }
}
