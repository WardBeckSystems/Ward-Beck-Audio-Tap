// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ATEM switcher protocol over UDP (User Datagram Protocol) port 9910: the packets, the state they bring and the
//! commands. Written from the open descriptions of the reverse-engineered protocol (docs.openswitcher.org); no vendor
//! SDK (Software Development Kit) and no other implementation's code is used.
//!
//! A packet: 12 bytes of header, then command blocks (big endian):
//!   bytes 0-1   flags in the top 5 bits (0x08 reliable, 0x10 hello, 0x20 retransmission, 0x40 asks for a
//!               retransmission, 0x80 acknowledgement), then the packet length with the header
//!   bytes 2-3   session
//!   bytes 4-5   the packet number that is acknowledged
//!   bytes 10-11 the sender's own packet number
//! A command block: u16 length with its 8-byte head, 2 bytes unused, 4 characters of name, data.
//!
//! The hello: the hello flag with 01 00 00 00 00 00 00 00; the switcher answers with the flag and 02 (accepted) first; the client
//! acknowledges. The switcher then sends its whole state and `InCm`, and each change after that. Every reliable packet
//! is acknowledged by its number.

use std::collections::{BTreeMap, BTreeSet};

pub const PORT: u16 = 9910;
pub const RELIABLE: u8 = 0x08;
pub const HELLO: u8 = 0x10;
pub const ACKNOWLEDGE: u8 = 0x80;
const HEADER: usize = 12;

/// A packet as it was read.
#[derive(Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub flags: u8,
    pub session: u16,
    pub number: u16,
    pub payload: &'a [u8],
}

pub fn read(bytes: &[u8]) -> Option<Packet<'_>> {
    let word = |place: usize| Some(u16::from_be_bytes([*bytes.get(place)?, *bytes.get(place + 1)?]));
    let length = usize::from(word(0)? & 0x07ff);
    if length < HEADER || length > bytes.len() {
        return None;
    }
    Some(Packet { flags: bytes[0] & 0xf8, session: word(2)?, number: word(10)?, payload: &bytes[HEADER..length] })
}

/// Writes a packet.
pub fn write(flags: u8, session: u16, acknowledged: u16, number: u16, payload: &[u8]) -> Vec<u8> {
    let length = (HEADER + payload.len()) as u16;
    let mut bytes = Vec::with_capacity(usize::from(length));
    bytes.extend_from_slice(&((u16::from(flags) << 8) | (length & 0x07ff)).to_be_bytes());
    bytes.extend_from_slice(&session.to_be_bytes());
    bytes.extend_from_slice(&acknowledged.to_be_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&number.to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

/// Writes one command block.
pub fn command(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut block = ((8 + data.len()) as u16).to_be_bytes().to_vec();
    block.extend_from_slice(&[0, 0]);
    block.extend_from_slice(name);
    block.extend_from_slice(data);
    block
}

pub fn cut(mix_effect: u8) -> Vec<u8> {
    command(b"DCut", &[mix_effect, 0, 0, 0])
}

pub fn automatic(mix_effect: u8) -> Vec<u8> {
    command(b"DAut", &[mix_effect, 0, 0, 0])
}

/// `preview` false: the programme bus.
pub fn select(mix_effect: u8, source: u16, preview: bool) -> Vec<u8> {
    let source = source.to_be_bytes();
    command(if preview { b"CPvI" } else { b"CPgI" }, &[mix_effect, 0, source[0], source[1]])
}

/// What the switcher said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Switcher {
    pub product: String,
    /// source → (long name, short name)
    pub inputs: BTreeMap<u16, (String, String)>,
    /// mix effect → (programme source, preview source)
    pub buses: BTreeMap<u8, (u16, u16)>,
    /// the mix effects whose transition runs now (a mix, or the lever between its ends)
    pub in_transition: BTreeSet<u8>,
    /// source → (programme, preview)
    pub tally: BTreeMap<u16, (bool, bool)>,
    /// `InCm` arrived: the first state is whole
    pub complete: bool,
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).chars().filter(|character| !character.is_control()).collect()
}

impl Switcher {
    /// Takes the command blocks of a packet. Unknown names are passed over; a block that is cut short ends the reading.
    pub fn take(&mut self, mut payload: &[u8]) {
        while payload.len() >= 8 {
            let length = usize::from(u16::from_be_bytes([payload[0], payload[1]]));
            if length < 8 || length > payload.len() {
                return;
            }
            let (name, data) = (&payload[4..8], &payload[8..length]);
            let word = |place: usize| data.get(place..place + 2).map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
            match name {
                b"_pin" => self.product = text(&data[..data.len().min(40)]),
                b"InPr" => {
                    if let (Some(source), Some(long), Some(short)) = (word(0), data.get(2..22), data.get(22..26)) {
                        if self.inputs.len() < 512 || self.inputs.contains_key(&source) {
                            self.inputs.insert(source, (text(long), text(short)));
                        }
                    }
                }
                b"PrgI" | b"PrvI" => {
                    if let (Some(&mix_effect), Some(source)) = (data.first(), word(2)) {
                        let bus = self.buses.entry(mix_effect.min(7)).or_default();
                        if name == b"PrgI" { bus.0 = source } else { bus.1 = source }
                    }
                }
                b"TrPs" => {
                    if let (Some(&mix_effect), Some(&runs)) = (data.first(), data.get(1)) {
                        if runs != 0 { self.in_transition.insert(mix_effect.min(7)); } else { self.in_transition.remove(&mix_effect.min(7)); }
                    }
                }
                b"TlSr" => {
                    let count = usize::from(word(0).unwrap_or(0));
                    self.tally = data.get(2..).unwrap_or_default().chunks_exact(3).take(count.min(512)).map(|light| (u16::from_be_bytes([light[0], light[1]]), (light[2] & 1 != 0, light[2] & 2 != 0))).collect();
                }
                b"InCm" => self.complete = true,
                _ => {}
            }
            payload = &payload[length..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_and_commands() {
        let hello = write(HELLO, 0x53ab, 0, 0, &[1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&hello[..4], &[0x10, 0x14, 0x53, 0xab]);
        assert_eq!(read(&hello).unwrap().flags, HELLO);
        assert!(read(&hello[..10]).is_none());
        assert_eq!(cut(1), [0, 12, 0, 0, b'D', b'C', b'u', b't', 1, 0, 0, 0]);
        assert_eq!(select(0, 0x0102, true), [0, 12, 0, 0, b'C', b'P', b'v', b'I', 0, 0, 1, 2]);
    }

    #[test]
    fn the_state_is_taken() {
        let mut payload = command(b"_pin", b"ATEM Mini\0\0\0\0\0\0");
        let mut input = vec![0, 1];
        input.extend_from_slice(b"CAMERA ONE\0\0\0\0\0\0\0\0\0\0CAM1");
        payload.extend(command(b"InPr", &input));
        payload.extend(command(b"PrgI", &[0, 0, 0, 1]));
        payload.extend(command(b"PrvI", &[0, 0, 0, 2, 0, 0, 0, 0]));
        payload.extend(command(b"TlSr", &[0, 2, 0, 1, 1, 0, 2, 2, 0]));
        payload.extend(command(b"Zzzz", &[9; 3]));
        payload.extend(command(b"InCm", &[1, 0, 0, 0]));
        let mut switcher = Switcher::default();
        switcher.take(&payload);
        assert_eq!(switcher.product, "ATEM Mini");
        assert_eq!(switcher.inputs[&1], ("CAMERA ONE".into(), "CAM1".into()));
        assert_eq!(switcher.buses[&0], (1, 2));
        assert_eq!(switcher.tally, BTreeMap::from([(1, (true, false)), (2, (false, true))]));
        assert!(switcher.complete);
        switcher.take(&command(b"TrPs", &[0, 1, 12, 0, 19, 136, 0, 0]));
        assert!(switcher.in_transition.contains(&0), "a mix runs");
        switcher.take(&command(b"TrPs", &[0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(switcher.in_transition.is_empty(), "the mix ended");
        switcher.take(&[0, 200, 0, 0, b'P', b'r', b'g', b'I']); // cut short
        assert_eq!(switcher.buses[&0], (1, 2));
    }
}
