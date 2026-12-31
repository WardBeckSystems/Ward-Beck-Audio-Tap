// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Table sections in packets, both ways. A section can cross packet boundaries, and one packet can hold the end of one
//! section and the start of the next.

use std::collections::BTreeMap;

use crate::{header, PACKET_SIZE};

/// The parts of sections that have arrived.
#[derive(Default)]
pub(crate) struct SectionAssembler {
    /// Packet identifier → the part of a section that has arrived.
    partial: BTreeMap<u16, Vec<u8>>,
}

impl SectionAssembler {
    /// Forgets the part of a section, after a lost packet. Tells if there was one.
    pub(crate) fn discard(&mut self, packet_identifier: u16) -> bool {
        self.partial.remove(&packet_identifier).is_some()
    }

    pub(crate) fn retain(&mut self, keep: impl Fn(u16) -> bool) {
        self.partial.retain(|packet_identifier, _| keep(*packet_identifier));
    }

    /// Reads the payload of one packet. Gives the sections that are now whole.
    pub(crate) fn read(&mut self, packet_identifier: u16, unit_start: bool, payload: &[u8]) -> Vec<Vec<u8>> {
        let mut whole = Vec::new();
        if unit_start {
            // The pointer field says where the first new section starts; the bytes before it end the last one.
            let start = 1 + payload[0] as usize;
            if start > payload.len() {
                self.discard(packet_identifier);
                return whole;
            }
            if let Some(mut bytes) = self.partial.remove(&packet_identifier) {
                bytes.extend_from_slice(&payload[1..start]);
                self.cut(packet_identifier, &bytes, &mut whole);
                self.partial.remove(&packet_identifier);
            }
            self.cut(packet_identifier, &payload[start..], &mut whole);
        } else if let Some(mut bytes) = self.partial.remove(&packet_identifier) {
            bytes.extend_from_slice(payload);
            self.cut(packet_identifier, &bytes, &mut whole);
        }
        whole
    }

    /// Takes each whole section at the head of `bytes` and keeps the rest.
    fn cut(&mut self, packet_identifier: u16, bytes: &[u8], whole: &mut Vec<Vec<u8>>) {
        let mut rest = bytes;
        // A table identifier of 255 is stuffing: nothing more follows in this packet.
        while !rest.is_empty() && rest[0] != 0xff {
            let length = if rest.len() < 3 { None } else { Some(3 + twelve_bits(rest[1], rest[2])) };
            match length {
                Some(length) if length <= rest.len() => {
                    whole.push(rest[..length].to_vec());
                    rest = &rest[length..];
                }
                _ => {
                    self.partial.insert(packet_identifier, rest.to_vec());
                    break;
                }
            }
        }
    }
}

/// Puts one section in packets of its own, with stuffing after it. `counter` is the continuity counter of the packet
/// identifier: it moves on by one for each packet.
pub(crate) fn section_packets(packet_identifier: u16, section: &[u8], counter: &mut u8) -> Vec<[u8; PACKET_SIZE]> {
    let mut payload = vec![0]; // the pointer field: the section starts at once
    payload.extend_from_slice(section);
    payload
        .chunks(PACKET_SIZE - 4)
        .enumerate()
        .map(|(number, part)| {
            let mut packet = [0xff; PACKET_SIZE];
            packet[..4].copy_from_slice(&header(packet_identifier, number == 0, 0x10 | *counter));
            packet[4..4 + part.len()].copy_from_slice(part);
            *counter = (*counter + 1) & 0x0f;
            packet
        })
        .collect()
}

/// A 12-bit length field.
pub(crate) fn twelve_bits(high: u8, low: u8) -> usize {
    ((high & 0x0f) as usize) << 8 | low as usize
}
