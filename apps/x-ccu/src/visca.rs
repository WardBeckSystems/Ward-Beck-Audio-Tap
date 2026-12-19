// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU's own small set of VISCA exposure and colour commands: what a camera can be painted with at its head.
//!
//! Why its own: the PTZ bucket's crate (apps/x-ptz) is written at the same time and no crate depends on another
//! application (Tap DOCUMENTATION.md §4). These are only the shading commands; pan / tilt / zoom are the PTZ's.
//!
//! The commands (VISCA, camera address 1, as Sony BRC / SRG and most PTZ cameras take them):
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
//! Sent on UDP: to port 52381 in the VISCA-over-IP frame (8-byte header: 01 00, payload length, sequence number),
//! to any other port as bare VISCA (PTZOptics and others on 1259).

use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// The port of Sony's VISCA over IP. Why: on this port a command goes in its 8-byte frame.
pub const VISCA_IP_PORT: u16 = 52381;

/// The shutter speeds (1 / s) of the camera's SHUTTER positions 0x00, 0x01 … (Sony's 60 Hz table).
/// Why: SHUTTER is set in Hz on the face; the camera takes a position.
pub const SHUTTER_TABLE: [u32; 22] = [1, 2, 4, 8, 15, 30, 60, 90, 100, 125, 180, 250, 350, 500, 725, 1000, 1500, 2000, 3000, 4000, 6000, 10000];

/// Gives a 16-bit value as the four nibbles 0p 0q 0r 0s. Why: VISCA sends a direct value so.
fn nibbles(v: u16) -> [u8; 4] {
    [((v >> 12) & 0xF) as u8, ((v >> 8) & 0xF) as u8, ((v >> 4) & 0xF) as u8, (v & 0xF) as u8]
}

/// Gives a "direct" command 81 01 04 `op` 0p 0q 0r 0s FF. Why: iris, shutter, gain and R / B gain share the form.
fn direct(op: u8, v: u16) -> Vec<u8> {
    let n = nibbles(v);
    vec![0x81, 0x01, 0x04, op, n[0], n[1], n[2], n[3], 0xFF]
}

/// AE manual. Why: a camera in auto exposure ignores a direct iris, shutter or gain.
pub fn ae_manual() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x39, 0x03, 0xFF]
}
/// WB manual. Why: a camera in auto white balance ignores a direct R or B gain.
pub fn wb_manual() -> Vec<u8> {
    vec![0x81, 0x01, 0x04, 0x35, 0x05, 0xFF]
}
/// IRIS from `open` 0 … 100 % to position 0x00 … 0x11. Why: IRIS is a percentage on the face, as SPOG's.
pub fn iris(open: f64) -> Vec<u8> {
    direct(0x4B, ((open.clamp(0.0, 100.0) / 100.0) * 17.0).round() as u16)
}
/// Gives the SHUTTER position nearest to `hz` (1 / s). Why: the camera's table is not linear.
pub fn shutter_pos(hz: f64) -> u16 {
    let mut best = 0;
    for (i, s) in SHUTTER_TABLE.iter().enumerate() {
        if (*s as f64 - hz).abs() < (SHUTTER_TABLE[best] as f64 - hz).abs() {
            best = i;
        }
    }
    best as u16
}
/// SHUTTER at `hz`. Why: SHUTTER 50-1000 Hz (issue #194).
pub fn shutter(hz: f64) -> Vec<u8> {
    direct(0x4A, shutter_pos(hz))
}
/// M.GAIN from −100 … +100 % to position 0x00 … 0x0F. Why: the camera's gain steps.
pub fn gain(pct: f64) -> Vec<u8> {
    direct(0x4C, (((pct.clamp(-100.0, 100.0) + 100.0) / 200.0) * 15.0).round() as u16)
}
/// R GAIN (`red`) or B GAIN from −100 … +100 % to 0x00 … 0xFF, 0x80 at 0. Why: the camera's white balance trims.
pub fn rb_gain(red: bool, pct: f64) -> Vec<u8> {
    let v = (128.0 + pct.clamp(-100.0, 100.0) * 1.27).round().clamp(0.0, 255.0) as u16;
    direct(if red { 0x43 } else { 0x44 }, v)
}
/// SATURATION from 0 … 200 % to colour gain 0x0 (60 %) … 0xE (200 %), 10 % a step. Why: the camera's colour gain.
pub fn saturation(pct: f64) -> Vec<u8> {
    let p = (((pct.clamp(60.0, 200.0) - 60.0) / 10.0).round() as u8).min(0x0E);
    vec![0x81, 0x01, 0x04, 0x49, 0x00, 0x00, 0x00, p, 0xFF]
}
/// AUTO WB: one-push mode, then the trigger. Why: the AUTO WB key (issue #194).
pub fn auto_wb() -> Vec<Vec<u8>> {
    vec![vec![0x81, 0x01, 0x04, 0x35, 0x03, 0xFF], vec![0x81, 0x01, 0x04, 0x10, 0x05, 0xFF]]
}

/// The sequence number of the VISCA-over-IP frames. Why: the camera answers each by it.
static SEQ: AtomicU32 = AtomicU32::new(1);

/// Gives the VISCA-over-IP frame of `cmd`: 01 00, the payload length, the sequence number, the payload.
pub fn frame(cmd: &[u8], seq: u32) -> Vec<u8> {
    let mut f = vec![0x01, 0x00, 0x00, cmd.len() as u8];
    f.extend_from_slice(&seq.to_be_bytes());
    f.extend_from_slice(cmd);
    f
}

/// Splits `host:port`; a bare host takes 52381. Why: the user types the camera's address.
pub fn port_of(addr: &str) -> u16 {
    addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(VISCA_IP_PORT)
}

/// Sends the commands `cmds` to the camera at `addr` (`host:port`), in order, 20 ms apart. Gives the error, if any.
///
/// Why: UDP and no wait for the answer: a camera that is not there must not hold the face. The camera's answers
/// (ACK / completion) are not read; a wrong address shows only as a camera that does not change.
pub fn send(addr: &str, cmds: &[Vec<u8>]) -> Result<(), String> {
    if cmds.is_empty() {
        return Ok(());
    }
    let target = if addr.contains(':') { addr.to_string() } else { format!("{addr}:{VISCA_IP_PORT}") };
    let to = target.to_socket_addrs().map_err(|e| format!("VISCA {target}: {e}"))?.next().ok_or(format!("VISCA {target}: no address"))?;
    let sock = UdpSocket::bind(if to.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" }).map_err(|e| e.to_string())?;
    let framed = to.port() == VISCA_IP_PORT;
    for (i, c) in cmds.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let bytes = if framed { frame(c, SEQ.fetch_add(1, Ordering::Relaxed)) } else { c.clone() };
        sock.send_to(&bytes, to).map_err(|e| format!("VISCA {target}: {e}"))?;
    }
    Ok(())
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
        assert_eq!(rb_gain(true, 0.0), vec![0x81, 0x01, 0x04, 0x43, 0, 0, 8, 0, 0xFF]);
        assert_eq!(rb_gain(false, 100.0)[3], 0x44);
        assert_eq!(saturation(100.0)[7], 4);
    }

    /// SHUTTER picks the nearest position of the table.
    #[test]
    fn shutter_picks_the_nearest_speed() {
        assert_eq!(SHUTTER_TABLE[shutter_pos(50.0) as usize], 60);
        assert_eq!(SHUTTER_TABLE[shutter_pos(1000.0) as usize], 1000);
        assert_eq!(SHUTTER_TABLE[shutter_pos(120.0) as usize], 125);
    }

    /// The VISCA-over-IP frame: 01 00, the length, the sequence number, the payload.
    #[test]
    fn frame_has_the_sony_header() {
        let f = frame(&ae_manual(), 7);
        assert_eq!(&f[..8], &[0x01, 0x00, 0x00, 6, 0, 0, 0, 7]);
        assert_eq!(&f[8..], &ae_manual()[..]);
    }

    /// A command reaches a listener on the loopback: bare on a port that is not 52381.
    #[test]
    fn send_reaches_a_loopback_camera() {
        let cam = UdpSocket::bind("127.0.0.1:0").unwrap();
        cam.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let addr = cam.local_addr().unwrap().to_string();
        send(&addr, &[iris(50.0)]).unwrap();
        let mut buf = [0u8; 64];
        let n = cam.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], &iris(50.0)[..]);
        assert_eq!(port_of("10.0.0.2"), VISCA_IP_PORT);
    }
}
