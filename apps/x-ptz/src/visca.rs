// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! VISCA and VISCA over IP: the bytes of each command, inquiry and reply the PTZ engine uses.
//!
//! Why a separate file: the wire format is one job. The driver (driver.rs) sends these bytes, the simulator (sim.rs)
//! reads them, and the unit tests pin them, so a typo in a byte shows here and not on a camera.
//!
//! VISCA over IP (UDP 52381) wraps each VISCA message in an 8-byte header: the payload type (2 bytes), the payload
//! length (2 bytes) and a sequence number (4 bytes), all big-endian. The camera answers with the same sequence number.
//!
//! The units: pan and tilt in degrees, zoom and focus as 0 … 100 % of their travel (focus: 0 near … 100 far), iris
//! as an f-number. The numbers that turn these into steps differ between heads and live in profile.rs.
//!
//! `81 01 06 50` and `81 09 06 51` are not Sony VISCA: they are the WBS extension for a robotic pedestal or a track
//! (PED up / down, DOLLY in / out, and their position). A head without them answers a syntax error, and the engine
//! then hides those axes (#192).

use crate::profile::Profile;

/// The payload type of a VISCA command. Why: the IP header says what the payload is.
pub const PT_COMMAND: u16 = 0x0100;
/// The payload type of a VISCA inquiry.
pub const PT_INQUIRY: u16 = 0x0110;
/// The payload type of a VISCA reply (ACK, completion, error, inquiry answer).
pub const PT_REPLY: u16 = 0x0111;
/// The payload type of a control command (sequence reset).
pub const PT_CONTROL: u16 = 0x0200;
/// The payload type of a control reply.
pub const PT_CONTROL_REPLY: u16 = 0x0201;
/// The UDP port of VISCA over IP. Why: discovery and a new camera default to it.
pub const PORT: u16 = 52381;

/// The full zoom travel in VISCA steps (wide 0 … tele 0x4000).
pub const ZOOM_MAX: f64 = 16384.0;
/// The iris positions (0x00 closed … 0x11 open). Why: f/15.8 is position 1, f/1.8 is position 17.
pub const IRIS_STEPS: f64 = 17.0;
/// The widest and the smallest aperture this engine sends (the SPOG camera-control range).
pub const F_OPEN: f64 = 1.8;
pub const F_SHUT: f64 = 15.8;
/// The fastest VISCA pan speed (0x18) and tilt speed (0x17).
pub const PAN_SPEED_MAX: u8 = 0x18;
pub const TILT_SPEED_MAX: u8 = 0x17;
/// The fastest pan and tilt speed of a head whose speed step is "extended".
pub const EXTENDED_SPEED_MAX: u8 = 0x32;
/// The fastest variable speed of zoom and focus (0 … 7).
pub const VAR_MAX: u8 = 7;
/// The fastest speed of the WBS pedestal / track extension.
pub const AXIS_SPEED_MAX: u8 = 0x18;

/// Wraps a VISCA message in its IP header. Why: every UDP datagram to a camera starts with it.
pub fn wrap(payload_type: u16, seq: u32, msg: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + msg.len());
    v.extend_from_slice(&payload_type.to_be_bytes());
    v.extend_from_slice(&(msg.len() as u16).to_be_bytes());
    v.extend_from_slice(&seq.to_be_bytes());
    v.extend_from_slice(msg);
    v
}

/// Splits a datagram into (payload type, sequence, message). None: shorter than its header says.
/// Why: the driver matches replies by sequence; the simulator reads commands.
pub fn unwrap(d: &[u8]) -> Option<(u16, u32, &[u8])> {
    if d.len() < 8 {
        return None;
    }
    let pt = u16::from_be_bytes([d[0], d[1]]);
    let len = u16::from_be_bytes([d[2], d[3]]) as usize;
    let seq = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
    d.get(8..8 + len).map(|m| (pt, seq, m))
}

/// The control message that resets the camera's sequence counter. Why: the first message to a camera.
pub fn reset_seq(seq: u32) -> Vec<u8> {
    wrap(PT_CONTROL, seq, &[0x01])
}

/// Puts a 16-bit value as four nibbles (0p 0q 0r 0s). Why: VISCA sends positions so.
fn nibbles(v: u16) -> [u8; 4] {
    [((v >> 12) & 0xF) as u8, ((v >> 8) & 0xF) as u8, ((v >> 4) & 0xF) as u8, (v & 0xF) as u8]
}

/// Reads four nibbles as a 16-bit value. Why: inquiry answers carry positions so.
pub fn from_nibbles(n: &[u8]) -> Option<u16> {
    (n.len() >= 4).then(|| n[..4].iter().fold(0u16, |a, b| (a << 4) | (*b as u16 & 0xF)))
}

/// Scales a signed speed −1 … 1 to 1 … `max` and its direction (−1, 0, 1). Why: the stick sends a rate, VISCA a step.
pub fn speed(v: f64, max: u8) -> (u8, i8) {
    let a = v.abs().min(1.0);
    if a < 0.02 {
        return (1, 0);
    }
    (((a * max as f64).round() as u8).clamp(1, max), if v > 0.0 { 1 } else { -1 })
}

/// Pan-tiltDrive: pan (+ = right) and tilt (+ = up) at signed speeds −1 … 1; 0 on both stops the head.
pub fn pan_tilt_drive(pan: f64, tilt: f64) -> Vec<u8> {
    pan_tilt_drive_within(pan, tilt, PAN_SPEED_MAX, TILT_SPEED_MAX)
}

/// Pan-tiltDrive for a head whose fastest speed bytes are `pan_maximum` and `tilt_maximum`.
pub fn pan_tilt_drive_within(pan: f64, tilt: f64, pan_maximum: u8, tilt_maximum: u8) -> Vec<u8> {
    let (ps, pd) = speed(pan, pan_maximum);
    let (ts, td) = speed(tilt, tilt_maximum);
    let x = match pd { 1 => 0x02, -1 => 0x01, _ => 0x03 };
    let y = match td { 1 => 0x01, -1 => 0x02, _ => 0x03 };
    vec![0x81, 0x01, 0x06, 0x01, ps, ts, x, y, 0xFF]
}

/// Pan-tiltDrive Stop. Why: STOP and a stick let go.
pub fn pan_tilt_stop() -> Vec<u8> {
    vec![0x81, 0x01, 0x06, 0x01, 0x01, 0x01, 0x03, 0x03, 0xFF]
}

/// Degrees to the head's steps as `nibble_count` nibbles of two's complement, held inside what they can carry.
pub fn degree_nibbles(degrees: f64, units_per_degree: f64, nibble_count: usize) -> Vec<u8> {
    let half = 1i64 << (nibble_count * 4 - 1);
    let steps = ((degrees * units_per_degree).round() as i64).clamp(-half, half - 1);
    (0..nibble_count).rev().map(|place| ((steps >> (place * 4)) & 0xF) as u8).collect()
}

/// Nibbles of two's complement to degrees. Why: the read-back.
pub fn nibbles_to_degrees(nibble_list: &[u8], units_per_degree: f64) -> f64 {
    let half = 1i64 << (nibble_list.len() * 4 - 1);
    let raw = nibble_list.iter().fold(0i64, |total, nibble| (total << 4) | (*nibble as i64 & 0xF));
    let steps = if raw >= half { raw - 2 * half } else { raw };
    steps as f64 / units_per_degree
}

/// Pan-tiltDrive AbsolutePosition: pan and tilt in degrees at speed 0 … 1. Why: a fly-to steps through these.
pub fn pan_tilt_absolute(profile: &Profile, pan_degrees: f64, tilt_degrees: f64, rate: f64, pan_maximum: u8, tilt_maximum: u8) -> Vec<u8> {
    let (pan_speed, _) = speed(rate.max(0.05), pan_maximum);
    let (tilt_speed, _) = speed(rate.max(0.05), tilt_maximum);
    let mut message = vec![0x81, 0x01, 0x06, 0x02, pan_speed, if profile.absolute_tilt_speed { tilt_speed } else { 0x00 }];
    message.extend(degree_nibbles(pan_degrees, profile.units_per_degree, profile.pan_nibbles));
    message.extend(degree_nibbles(tilt_degrees, profile.units_per_degree, profile.tilt_nibbles));
    message.push(0xFF);
    message
}

/// Zoom at a signed speed (+ = tele, − = wide, 0 = stop). Why: the ZOOM rocker.
pub fn zoom_drive(v: f64) -> Vec<u8> {
    let (s, d) = speed(v, VAR_MAX);
    let b = match d { 1 => 0x20 | s, -1 => 0x30 | s, _ => 0x00 };
    vec![0x81, 0x01, 0x04, 0x07, b, 0xFF]
}

/// Zoom Direct to 0 … 100 %. Why: the ZOOM position knob.
pub fn zoom_direct(pct: f64) -> Vec<u8> {
    let u = ((pct.clamp(0.0, 100.0) / 100.0) * ZOOM_MAX).round() as u16;
    let mut v = vec![0x81, 0x01, 0x04, 0x47];
    v.extend(nibbles(u));
    v.push(0xFF);
    v
}

/// Focus at a signed speed (+ = far, − = near, 0 = stop). Why: a focus rocker, and the knob's fine nudge.
pub fn focus_drive(v: f64) -> Vec<u8> {
    let (s, d) = speed(v, VAR_MAX);
    let b = match d { 1 => 0x20 | s, -1 => 0x30 | s, _ => 0x00 };
    vec![0x81, 0x01, 0x04, 0x08, b, 0xFF]
}

/// Focus Direct to 0 … 100 % (near … far). Why: the FOCUS knob. On the wire the numbers usually run the other way.
pub fn focus_direct(profile: &Profile, percent: f64) -> Vec<u8> {
    let (near, far) = (profile.focus_near as f64, profile.focus_far as f64);
    let u = (near + (far - near) * percent.clamp(0.0, 100.0) / 100.0).round() as u16;
    let mut v = vec![0x81, 0x01, 0x04, 0x48];
    v.extend(nibbles(u));
    v.push(0xFF);
    v
}

/// Focus mode: auto (AF lit) or manual. Why: the AF key.
pub fn focus_auto(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x38, if on { 0x02 } else { 0x03 }, 0xFF]
}

/// Exposure mode: full auto (AUTO IRIS lit) or manual. Why: the AUTO IRIS key; turning IRIS sends manual first.
pub fn auto_iris(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x39, if on { 0x00 } else { 0x03 }, 0xFF]
}

/// The f-number to the iris position (f/15.8 → 1 … f/1.8 → 17, linear in f). Why: the IRIS knob speaks f-stops.
pub fn f_to_iris(f: f64) -> u16 {
    let t = (F_SHUT - f.clamp(F_OPEN, F_SHUT)) / (F_SHUT - F_OPEN);
    (1.0 + t * (IRIS_STEPS - 1.0)).round() as u16
}

/// The iris position to the f-number. Why: the read-back.
pub fn iris_to_f(p: u16) -> f64 {
    let t = ((p as f64).clamp(1.0, IRIS_STEPS) - 1.0) / (IRIS_STEPS - 1.0);
    ((F_SHUT - t * (F_SHUT - F_OPEN)) * 10.0).round() / 10.0
}

/// The head's focus position as 0 … 100 % (near … far). Why: the read-back.
pub fn focus_percent(profile: &Profile, position: u16) -> f64 {
    let (near, far) = (profile.focus_near as f64, profile.focus_far as f64);
    (((position as f64 - near) / (far - near)).clamp(0.0, 1.0) * 1000.0).round() / 10.0
}

/// Iris Direct to a position. Why: the IRIS knob.
pub fn iris_direct(position: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x4B, 0x00, 0x00, (position >> 4) & 0xF, position & 0xF, 0xFF]
}

/// Memory Set (`set`) or Recall of preset `k` (0-based). Why: the PRESETS keys use the head's own memories.
pub fn memory(set: bool, k: u8) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x3F, if set { 0x01 } else { 0x02 }, k, 0xFF]
}

/// Which extra axis of the WBS pedestal / track extension. Why: PED and DOLLY share one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Ped,
    Dolly,
}

/// The WBS extension: drive the pedestal (+ = up) or the track (+ = in) at a signed speed. Not Sony VISCA.
pub fn axis_drive(a: Axis, v: f64) -> Vec<u8> {
    let (s, d) = speed(v, AXIS_SPEED_MAX);
    let dir = match d { 1 => 0x01, -1 => 0x02, _ => 0x03 };
    vec![0x81, 0x01, 0x06, 0x50, if a == Axis::Ped { 0x01 } else { 0x02 }, s, dir, 0xFF]
}

/// The inquiries the read-back sends (every 200 ms while a face shows). Why: one list for the driver and the tests.
pub const INQ_SPEED_STEP: [u8; 5] = [0x81, 0x09, 0x06, 0x45, 0xFF];
pub const INQ_PAN_TILT: [u8; 5] = [0x81, 0x09, 0x06, 0x12, 0xFF];
pub const INQ_ZOOM: [u8; 5] = [0x81, 0x09, 0x04, 0x47, 0xFF];
pub const INQ_FOCUS: [u8; 5] = [0x81, 0x09, 0x04, 0x48, 0xFF];
pub const INQ_FOCUS_MODE: [u8; 5] = [0x81, 0x09, 0x04, 0x38, 0xFF];
pub const INQ_AE_MODE: [u8; 5] = [0x81, 0x09, 0x04, 0x39, 0xFF];
pub const INQ_IRIS: [u8; 5] = [0x81, 0x09, 0x04, 0x4B, 0xFF];
/// The WBS extension: the pedestal height and the track position (each four nibbles, mm, signed). Not Sony VISCA.
pub const INQ_AXES: [u8; 5] = [0x81, 0x09, 0x06, 0x51, 0xFF];
/// CAM_VersionInq: what discovery sends to find VISCA heads on a subnet.
pub const INQ_VERSION: [u8; 5] = [0x81, 0x09, 0x00, 0x02, 0xFF];

/// What a reply is. Why: the driver waits for completion, and reads answers.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    Ack,
    Done,
    /// an inquiry answer: the bytes between `90 50` and `FF`
    Answer(&'a [u8]),
    /// an error code (02 syntax, 03 buffer full, 41 not executable …)
    Error(u8),
}

/// Reads a VISCA reply message (no IP header). Why: one parser for the driver.
pub fn reply(m: &[u8]) -> Option<Reply<'_>> {
    if m.len() < 3 || m[0] != 0x90 || *m.last()? != 0xFF {
        return None;
    }
    match m[1] & 0xF0 {
        0x40 => Some(Reply::Ack),
        0x50 if m.len() == 3 => Some(Reply::Done),
        0x50 => Some(Reply::Answer(&m[2..m.len() - 1])),
        0x60 => Some(Reply::Error(*m.get(2)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{BRC_X1000, BRC_X400, ILME_FR7, STANDARD};

    /// The header is big-endian type, length, sequence; unwrap gives it back.
    #[test]
    fn header_round_trip() {
        let d = wrap(PT_COMMAND, 0x0102_0304, &pan_tilt_stop());
        assert_eq!(&d[..8], &[0x01, 0x00, 0x00, 0x09, 0x01, 0x02, 0x03, 0x04]);
        let (pt, seq, m) = unwrap(&d).unwrap();
        assert_eq!((pt, seq, m), (PT_COMMAND, 0x0102_0304, &pan_tilt_stop()[..]));
        assert!(unwrap(&d[..10]).is_none(), "a short datagram is refused");
    }

    /// Right at full speed, up at half: the Sony bytes.
    #[test]
    fn drive_bytes() {
        assert_eq!(pan_tilt_drive(1.0, 0.0), [0x81, 0x01, 0x06, 0x01, 0x18, 0x01, 0x02, 0x03, 0xFF]);
        assert_eq!(pan_tilt_drive(-1.0, 0.5), [0x81, 0x01, 0x06, 0x01, 0x18, 0x0C, 0x01, 0x01, 0xFF]);
        assert_eq!(pan_tilt_drive(0.0, -1.0)[6..8], [0x03, 0x02]);
        assert_eq!(pan_tilt_drive(0.0, 0.0), pan_tilt_stop());
        assert_eq!(zoom_drive(1.0), [0x81, 0x01, 0x04, 0x07, 0x27, 0xFF]);
        assert_eq!(zoom_drive(-0.3), [0x81, 0x01, 0x04, 0x07, 0x32, 0xFF]);
        assert_eq!(zoom_drive(0.0), [0x81, 0x01, 0x04, 0x07, 0x00, 0xFF]);
    }

    /// −10° pan is two's complement in four nibbles; it reads back to −10°.
    #[test]
    fn absolute_and_back() {
        let message = pan_tilt_absolute(&STANDARD, -10.0, 5.0, 1.0, PAN_SPEED_MAX, TILT_SPEED_MAX);
        assert_eq!(message.len(), 15);
        assert_eq!(message[6..10], [0xF, 0xF, 0x7, 0x0]);
        assert!((nibbles_to_degrees(&message[6..10], 14.4) + 10.0).abs() < 0.01);
        assert!((nibbles_to_degrees(&message[10..14], 14.4) - 5.0).abs() < 0.01);
        assert_eq!(zoom_direct(100.0)[4..8], [0x4, 0x0, 0x0, 0x0]);
    }

    /// The end stops of each published command list, byte for byte.
    #[test]
    fn published_positions() {
        let x400 = pan_tilt_absolute(&BRC_X400, -170.0, 0.0, 1.0, PAN_SPEED_MAX, TILT_SPEED_MAX);
        assert_eq!(x400[5..10], [0x00, 0xD, 0xE, 0x0, 0x0], "DE00, tilt speed 00");
        assert_eq!(degree_nibbles(170.0, BRC_X400.units_per_degree, 4), [2, 2, 0, 0]);
        let x1000 = pan_tilt_absolute(&BRC_X1000, 170.0, 90.0, 1.0, PAN_SPEED_MAX, TILT_SPEED_MAX);
        assert_eq!(x1000.len(), 16, "five pan nibbles, four tilt");
        assert_eq!(x1000[6..11], [0x0, 0x9, 0xC, 0xA, 0x7]);
        assert_eq!(x1000[11..15], [0x5, 0x2, 0xE, 0xF]);
        assert_eq!(degree_nibbles(-170.0, BRC_X1000.units_per_degree, 5), [0xF, 0x6, 0x3, 0x5, 0x9]);
        assert_eq!(pan_tilt_absolute(&ILME_FR7, 0.0, 0.0, 1.0, PAN_SPEED_MAX, TILT_SPEED_MAX).len(), 17);
    }

    /// The focus knob runs near to far; the head's numbers run far to near.
    #[test]
    fn focus_runs_backwards_on_the_wire() {
        assert_eq!(focus_direct(&BRC_X400, 0.0)[4..8], [0xF, 0, 0, 0]);
        assert_eq!(focus_direct(&BRC_X400, 100.0)[4..8], [0x1, 0, 0, 0]);
        assert_eq!(focus_percent(&BRC_X400, 0x1000), 100.0);
        assert_eq!(focus_percent(&ILME_FR7, 0xFFFF), 0.0);
    }

    /// The iris scale: f/1.8 is wide open (17), f/15.8 the smallest (1), and back.
    #[test]
    fn iris_scale() {
        assert_eq!(f_to_iris(1.8), 17);
        assert_eq!(f_to_iris(15.8), 1);
        assert_eq!(iris_to_f(17), 1.8);
        assert_eq!(iris_to_f(1), 15.8);
        assert_eq!(iris_direct(STANDARD.iris_position(1.8).unwrap()), [0x81, 0x01, 0x04, 0x4B, 0x00, 0x00, 0x01, 0x01, 0xFF]);
        assert_eq!(BRC_X400.iris_position(1.8), Some(0x19), "F2.0, the widest it has");
        assert_eq!(BRC_X1000.iris_position(15.8), Some(0x05));
        assert_eq!(BRC_X1000.iris_f_number(0x15), Some(2.8));
        assert_eq!(ILME_FR7.iris_position(4.0), None);
    }

    /// ACK, completion, an answer and an error are told apart.
    #[test]
    fn replies() {
        assert_eq!(reply(&[0x90, 0x41, 0xFF]), Some(Reply::Ack));
        assert_eq!(reply(&[0x90, 0x51, 0xFF]), Some(Reply::Done));
        assert_eq!(reply(&[0x90, 0x50, 0x02, 0xFF]), Some(Reply::Answer(&[0x02])));
        assert_eq!(reply(&[0x90, 0x60, 0x02, 0xFF]), Some(Reply::Error(0x02)));
        assert_eq!(reply(&[0x80, 0x41, 0xFF]), None);
        assert_eq!(memory(true, 2), [0x81, 0x01, 0x04, 0x3F, 0x01, 0x02, 0xFF]);
        assert_eq!(axis_drive(Axis::Ped, 1.0), [0x81, 0x01, 0x06, 0x50, 0x01, 0x18, 0x01, 0xFF]);
    }
}
