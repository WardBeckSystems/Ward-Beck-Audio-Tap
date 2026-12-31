// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU's (Camera Control Unit) own small set of VISCA (Video System Control Architecture) exposure and colour commands: what a camera can be painted with at its head.
//!
//! Why its own: the PTZ (Pan-Tilt-Zoom) bucket's crate (apps/x-ptz) is written at the same time and no crate depends on another
//! application (Tap DOCUMENTATION.md §4). These are only the shading commands; pan / tilt / zoom are the PTZ's.
//!
//! The commands of a camera with no model named (head.rs has the named models' own) (VISCA, camera address 1, as Sony BRC / SRG and most PTZ cameras take them):
//!
//! | Control | Command | Value |
//! |---|---|---|
//! | AE manual (before iris / shutter / gain) | 81 01 04 39 03 FF | |
//! | IRIS | 81 01 04 4B 00 00 0p 0q FF | 0x00 (closed) … 0x11 (open) |
//! | SHUTTER | 81 01 04 4A 00 00 0p 0q FF | the nearest of SHUTTER_TABLE |
//! | M.GAIN | 81 01 04 4C 00 00 0p 0q FF | 0x00 … 0x0F |
//! | WB manual (before R / B gain) | 81 01 04 35 05 FF | |
//! | R GAIN | 81 01 04 43 00 00 0p 0q FF | 0x00 … 0xFF, 0x80 = 0 |
//! | B GAIN | 81 01 04 44 00 00 0p 0q FF | 0x00 … 0xFF, 0x80 = 0 |
//! | SATURATION (colour gain) | 81 01 04 49 00 00 00 0p FF | 0x0 (60 %) … 0xE (200 %) |
//! | AUTO WB (one push) | 81 01 04 35 03 FF, then 81 01 04 10 05 FF | |
//!
//! Sent on UDP (User Datagram Protocol): to port 52381 in the VISCA-over-IP frame (8-byte header: 01 00, payload length, sequence number),
//! to any other port as bare VISCA (PTZOptics and others on 1259).

use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The port of Sony's VISCA over IP (Internet Protocol). Why: on this port a command goes in its 8-byte frame.
pub const VISCA_IP_PORT: u16 = 52381;

/// The shutter speeds (1 / s) of the camera's SHUTTER positions 0x00, 0x01 … (Sony's 60 Hertz table).
/// Why: SHUTTER is set in Hertz on the face; the camera takes a position.
pub const SHUTTER_TABLE: [u32; 22] = [1, 2, 4, 8, 15, 30, 60, 90, 100, 125, 180, 250, 350, 500, 725, 1000, 1500, 2000, 3000, 4000, 6000, 10000];

/// Gives a 16-bit value as the four nibbles 0p 0q 0r 0s. Why: VISCA sends a direct value so.
fn nibbles(value: u16) -> [u8; 4] {
    [((value >> 12) & 0xF) as u8, ((value >> 8) & 0xF) as u8, ((value >> 4) & 0xF) as u8, (value & 0xF) as u8]
}

/// Gives a "direct" command 81 01 04 `operation` 0p 0q 0r 0s FF. Why: iris, shutter, gain and R / B gain share the form.
fn direct(operation: u8, value: u16) -> Vec<u8> {
    let nibble_values = nibbles(value);
    vec![0x81, 0x01, 0x04, operation, nibble_values[0], nibble_values[1], nibble_values[2], nibble_values[3], 0xFF]
}

/// AE (auto exposure) manual. Why: a camera in auto exposure ignores a direct iris, shutter or gain.
pub fn exposure_manual() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x39, 0x03, 0xFF]
}
/// WB (white balance) manual. Why: a camera in auto white balance ignores a direct R or B gain.
pub fn white_balance_manual() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x35, 0x05, 0xFF]
}
/// IRIS at a camera's own position. Why: each head has its own range (head.rs).
pub fn iris_position(position: u16) -> Vec<u8> {
    direct(0x4B, position)
}
/// GAIN at a camera's own position.
pub fn gain_position(position: u16) -> Vec<u8> {
    direct(0x4C, position)
}
/// SHUTTER at a camera's own position.
pub fn shutter_at(position: u16) -> Vec<u8> {
    direct(0x4A, position)
}
/// The master black of the BRC (Sony's remote camera) heads: 81 01 7E 04 45 0p 0p FF, 0x00 (−48) … 0x30 (0) … 0x60 (48).
pub fn master_black(position: u16) -> Vec<u8> {
    let [_, _, high, low] = nibbles(position);
    vec![0x81, 0x01, 0x7E, 0x04, 0x45, high, low, 0xFF]
}
/// The gamma level of the BRC heads: 81 01 7E 01 71 0p 0p FF, 0x00 … 0x0E.
pub fn gamma_level(position: u16) -> Vec<u8> {
    let [_, _, high, low] = nibbles(position);
    vec![0x81, 0x01, 0x7E, 0x01, 0x71, high, low, 0xFF]
}
/// Colour bars on (02) or off (03): 81 01 04 7D 0p FF.
pub fn colour_bars(on: bool) -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x7D, if on { 0x02 } else { 0x03 }, 0xFF]
}
/// The ILME-FR7's master black: 81 01 05 48 0q 0q 0q 0q FF.
pub fn cinema_master_black(level: u16) -> Vec<u8> {
    let nibble_values = nibbles(level);
    vec![0x81, 0x01, 0x05, 0x48, nibble_values[0], nibble_values[1], nibble_values[2], nibble_values[3], 0xFF]
}
/// The ILME-FR7's R black (`red`) or B black: 81 01 7E 04 43 / 44 0q 0q 0q 0q FF.
pub fn cinema_black(red: bool, level: u16) -> Vec<u8> {
    let nibble_values = nibbles(level);
    vec![0x81, 0x01, 0x7E, 0x04, if red { 0x43 } else { 0x44 }, nibble_values[0], nibble_values[1], nibble_values[2], nibble_values[3], 0xFF]
}
/// The ILME-FR7's R gain (`red`) or B gain in white balance Memory A: 81 01 7E 04 46 / 56 02 0r 0r 0r 0r FF.
pub fn cinema_white_gain(red: bool, level: u16) -> Vec<u8> {
    let nibble_values = nibbles(level);
    vec![0x81, 0x01, 0x7E, 0x04, if red { 0x46 } else { 0x56 }, 0x02, nibble_values[0], nibble_values[1], nibble_values[2], nibble_values[3], 0xFF]
}
/// The one-push white balance trigger (the ILME-FR7's WB SET).
pub fn white_balance_trigger() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x10, 0x05, 0xFF]
}
/// IRIS from `open` 0 … 100 % to position 0x00 … 0x11. Why: IRIS is a percentage on the face, as SPOG's (Like.audio SPOG).
pub fn iris(open: f64) -> Vec<u8> {
    direct(0x4B, ((open.clamp(0.0, 100.0) / 100.0) * 17.0).round() as u16)
}
/// Gives the SHUTTER position nearest to `hertz` (1 / s). Why: the camera's table is not linear.
pub fn shutter_position(hertz: f64) -> u16 {
    let mut best = 0;
    for (index, speed) in SHUTTER_TABLE.iter().enumerate() {
        if (*speed as f64 - hertz).abs() < (SHUTTER_TABLE[best] as f64 - hertz).abs() {
            best = index;
        }
    }
    best as u16
}
/// SHUTTER at `hertz`. Why: SHUTTER 50-1000 Hertz (issue #194).
pub fn shutter(hertz: f64) -> Vec<u8> {
    direct(0x4A, shutter_position(hertz))
}
/// M.GAIN from −100 … +100 % to position 0x00 … 0x0F. Why: the camera's gain steps.
pub fn gain(percent: f64) -> Vec<u8> {
    direct(0x4C, (((percent.clamp(-100.0, 100.0) + 100.0) / 200.0) * 15.0).round() as u16)
}
/// R GAIN (`red`) or B GAIN from −100 … +100 % to 0x00 … 0xFF, 0x80 at 0. Why: the camera's white balance trims.
pub fn red_blue_gain(red: bool, percent: f64) -> Vec<u8> {
    let value = (128.0 + percent.clamp(-100.0, 100.0) * 1.27).round().clamp(0.0, 255.0) as u16;
    direct(if red { 0x43 } else { 0x44 }, value)
}
/// SATURATION from 0 … 200 % to colour gain 0x0 (60 %) … 0xE (200 %), 10 % a step. Why: the camera's colour gain.
pub fn saturation(percent: f64) -> Vec<u8> {
    let position = (((percent.clamp(60.0, 200.0) - 60.0) / 10.0).round() as u8).min(0x0E);
    vec![0x81, 0x01, 0x04, 0x49, 0x00, 0x00, 0x00, position, 0xFF]
}
/// AUTO WB (white balance): one-push mode, then the trigger. Why: the AUTO WB key (issue #194).
pub fn auto_white_balance() -> Vec<Vec<u8>> {
    vec![vec![0x81, 0x01, 0x04, 0x35, 0x03, 0xFF], white_balance_trigger()]
}

/// The sequence number of the VISCA-over-IP frames. Why: the camera answers each by it.
static SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// Gives the VISCA-over-IP frame of `command`: 01 00, the payload length, the sequence number, the payload.
pub fn frame(command: &[u8], sequence: u32) -> Vec<u8> {
    let mut framed = vec![0x01, 0x00, 0x00, command.len() as u8];
    framed.extend_from_slice(&sequence.to_be_bytes());
    framed.extend_from_slice(command);
    framed
}

/// Splits `host:port`; a bare host takes 52381. Why: the user types the camera's address.
pub fn port_of(address: &str) -> u16 {
    address.rsplit_once(':').and_then(|(_, port_text)| port_text.parse().ok()).unwrap_or(VISCA_IP_PORT)
}

/// The time a camera has to answer one command. Why: a camera on the local network answers within a frame or two;
/// longer and it is not there.
const ANSWER_WAIT: Duration = Duration::from_millis(400);

/// What the camera said to a command.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Answer {
    /// taken: y0 4z FF (acknowledge) is followed by y0 5z FF (completion)
    Acknowledged,
    Completed,
    /// refused: y0 6z ee FF, with the error code ee
    Refused(u8),
}

/// Reads one VISCA answer (no frame header). Why: acknowledge, completion and error differ in the second byte.
pub fn answer(message: &[u8]) -> Option<Answer> {
    if message.len() < 3 || message[0] & 0x80 == 0 || message.last() != Some(&0xFF) {
        return None;
    }
    match message[1] & 0xF0 {
        0x40 => Some(Answer::Acknowledged),
        0x50 => Some(Answer::Completed),
        0x60 => Some(Answer::Refused(message[2])),
        _ => None,
    }
}

/// Gives the words of an error code. Why: the face shows why the camera did not take a value.
pub fn refusal(code: u8) -> &'static str {
    match code {
        0x01 => "MESSAGE LENGTH ERROR",
        0x02 => "SYNTAX ERROR",
        0x03 => "COMMAND BUFFER FULL",
        0x04 => "COMMAND CANCELLED",
        0x05 => "NO SOCKET",
        0x41 => "NOT EXECUTABLE NOW",
        _ => "REFUSED",
    }
}

/// Waits for the camera to complete or refuse the command of frame `sequence` (None: bare VISCA, no frame).
/// Gives None when nothing came; an acknowledge with no completion counts as taken.
fn hear(socket: &UdpSocket, sequence: Option<u32>) -> Option<Answer> {
    let until = Instant::now() + ANSWER_WAIT;
    let mut heard = None;
    let mut buffer = [0u8; 64];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || socket.set_read_timeout(Some(left)).is_err() {
            return heard;
        }
        let Ok(length) = socket.recv(&mut buffer) else { return heard };
        let message = match sequence {
            Some(sent) if length > 8 && buffer[4..8] == sent.to_be_bytes() => &buffer[8..length],
            Some(_) => continue,
            None => &buffer[..length],
        };
        match answer(message) {
            Some(Answer::Acknowledged) => heard = Some(Answer::Acknowledged),
            Some(other) => return Some(other),
            None => {}
        }
    }
}

/// Sends the commands `commands` to the camera at `address` (`host:port`), in order, each after the answer to the one
/// before. Gives the first error: a refusal, or no answer (then the rest is not sent).
///
/// Why: the CCU's worker thread calls it, never the face; the error shows as the camera's `fault`.
pub fn send(address: &str, commands: &[Vec<u8>]) -> Result<(), String> {
    if commands.is_empty() {
        return Ok(());
    }
    let target = if address.contains(':') { address.to_string() } else { format!("{address}:{VISCA_IP_PORT}") };
    let failed = |error: &dyn std::fmt::Display| format!("VISCA {target}: {error}");
    let destination = target.to_socket_addrs().map_err(|error| failed(&error))?.next().ok_or(failed(&"no address"))?;
    if let Some(refusal) = wbs_net::refuse_send(destination.ip()) {
        return Err(failed(&refusal));
    }
    let socket = UdpSocket::bind(if destination.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" }).map_err(|error| failed(&error))?;
    socket.connect(destination).map_err(|error| failed(&error))?;
    let framed = destination.port() == VISCA_IP_PORT;
    let mut first_refusal = None;
    for command in commands {
        let sequence = framed.then(|| SEQUENCE.fetch_add(1, Ordering::Relaxed));
        let bytes = sequence.map_or_else(|| command.clone(), |number| frame(command, number));
        socket.send(&bytes).map_err(|error| failed(&error))?;
        match hear(&socket, sequence) {
            Some(Answer::Refused(code)) => {
                first_refusal.get_or_insert(failed(&refusal(code)));
            }
            Some(_) => {}
            None => return Err(failed(&"NO ANSWER")),
        }
    }
    first_refusal.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The direct commands carry their value as four nibbles.
    #[test]
    fn direct_values_are_nibbles() {
        assert_eq!(iris(100.0), vec![0x81, 0x01, 0x04, 0x4B, 0, 0, 1, 1, 0xFF]);
        assert_eq!(iris(0.0), vec![0x81, 0x01, 0x04, 0x4B, 0, 0, 0, 0, 0xFF]);
        assert_eq!(gain(100.0)[4..8], [0, 0, 0, 0xF]);
        assert_eq!(red_blue_gain(true, 0.0), vec![0x81, 0x01, 0x04, 0x43, 0, 0, 8, 0, 0xFF]);
        assert_eq!(red_blue_gain(false, 100.0)[3], 0x44);
        assert_eq!(saturation(100.0)[7], 4);
    }

    /// SHUTTER picks the nearest position of the table.
    #[test]
    fn shutter_picks_the_nearest_speed() {
        assert_eq!(SHUTTER_TABLE[shutter_position(50.0) as usize], 60);
        assert_eq!(SHUTTER_TABLE[shutter_position(1000.0) as usize], 1000);
        assert_eq!(SHUTTER_TABLE[shutter_position(120.0) as usize], 125);
    }

    /// The VISCA-over-IP frame: 01 00, the length, the sequence number, the payload.
    #[test]
    fn frame_has_the_sony_header() {
        let framed = frame(&exposure_manual(), 7);
        assert_eq!(&framed[..8], &[0x01, 0x00, 0x00, 6, 0, 0, 0, 7]);
        assert_eq!(&framed[8..], &exposure_manual()[..]);
    }

    /// Starts a camera on the loopback that answers each command with `replies`. Gives its address and what it got.
    fn camera(replies: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let address = socket.local_addr().unwrap().to_string();
        let thread = std::thread::spawn(move || {
            let mut buffer = [0u8; 64];
            let (length, from) = socket.recv_from(&mut buffer).unwrap();
            for reply in replies {
                socket.send_to(&reply, from).unwrap();
            }
            buffer[..length].to_vec()
        });
        (address, thread)
    }

    /// A command reaches a camera on the loopback (bare on a port that is not 52381); acknowledge and completion are taken.
    #[test]
    fn send_reaches_a_loopback_camera() {
        let (address, thread) = camera(vec![vec![0x90, 0x41, 0xFF], vec![0x90, 0x51, 0xFF]]);
        send(&address, &[iris(50.0)]).unwrap();
        assert_eq!(thread.join().unwrap(), iris(50.0));
        assert_eq!(port_of("10.0.0.2"), VISCA_IP_PORT);
    }

    /// An error answer and no answer are both told.
    #[test]
    fn a_refusal_and_silence_are_errors() {
        let (address, thread) = camera(vec![vec![0x90, 0x61, 0x41, 0xFF]]);
        assert!(send(&address, &[iris(50.0)]).unwrap_err().ends_with("NOT EXECUTABLE NOW"));
        thread.join().unwrap();
        let (address, thread) = camera(Vec::new());
        assert!(send(&address, &[iris(50.0)]).unwrap_err().ends_with("NO ANSWER"));
        thread.join().unwrap();
    }
}
