// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PES (Packetized Elementary Stream) packets: the parts from the transport packets are joined, the header is
//! taken off and the presentation time is read. A unit with a missing part is thrown away, never given short.

use std::collections::BTreeMap;

use crate::Counters;

/// The largest unit that is collected, in bytes. Why: a stream that never starts a new unit must not fill the memory.
const LARGEST_UNIT: usize = 4 << 20;
/// The most data of all units together that is collected, in bytes. Why: a stream can announce thousands of audio
/// streams, and each may stop just below `LARGEST_UNIT`.
pub(crate) const MOST_COLLECTED: usize = 64 << 20;

/// One access unit of an audio stream: the payload of one PES packet (one or more coded frames).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessUnit {
    pub packet_identifier: u16,
    /// The time to play it, in 90 kilohertz ticks (33 bits, so it starts again about every 26 hours). This is what
    /// keeps the audio with the picture.
    pub presentation_timestamp: Option<u64>,
    /// The time to decode it, when it differs from the presentation time (video with pictures sent out of order).
    pub decoding_timestamp: Option<u64>,
    pub data: Vec<u8>,
}

/// Packet identifier → the PES packet that is being collected.
#[derive(Default)]
pub(crate) struct Units {
    partial: BTreeMap<u16, Vec<u8>>,
    /// The bytes in `partial`.
    collected: usize,
}

impl Units {
    pub(crate) fn retain(&mut self, keep: impl Fn(u16) -> bool) {
        self.partial.retain(|packet_identifier, _| keep(*packet_identifier));
        self.collected = self.partial.values().map(Vec::len).sum();
    }

    /// Takes the unit in progress out.
    fn take(&mut self, packet_identifier: u16) -> Option<Vec<u8>> {
        let bytes = self.partial.remove(&packet_identifier)?;
        self.collected -= bytes.len();
        Some(bytes)
    }

    /// Throws away the unit in progress after a lost or unreadable packet.
    pub(crate) fn discard(&mut self, packet_identifier: u16, counters: &mut Counters) {
        if self.take(packet_identifier).is_some() {
            counters.damaged_units += 1;
        }
    }

    /// Reads the payload of one packet.
    pub(crate) fn read(&mut self, packet_identifier: u16, unit_start: bool, payload: &[u8], complete: &mut Vec<AccessUnit>, counters: &mut Counters) {
        if unit_start {
            if let Some(bytes) = self.take(packet_identifier) {
                close(packet_identifier, &bytes, complete, counters);
            }
            self.partial.insert(packet_identifier, Vec::new());
        }
        // With no start seen (joined in the middle, or after a loss) the data waits for the next start.
        let Some(bytes) = self.partial.get_mut(&packet_identifier) else { return };
        bytes.extend_from_slice(payload);
        self.collected += payload.len();
        let whole = declared_length(bytes).is_some_and(|length| bytes.len() >= length);
        if whole || bytes.len() > LARGEST_UNIT || self.collected > MOST_COLLECTED {
            if let Some(bytes) = self.take(packet_identifier) {
                if whole {
                    close(packet_identifier, &bytes, complete, counters);
                } else {
                    counters.damaged_units += 1;
                }
            }
        }
    }

    /// Ends every unit at the end of the stream.
    pub(crate) fn finish(&mut self, complete: &mut Vec<AccessUnit>, counters: &mut Counters) {
        self.collected = 0;
        for (packet_identifier, bytes) in std::mem::take(&mut self.partial) {
            close(packet_identifier, &bytes, complete, counters);
        }
    }
}

/// The length of the whole PES packet that its header gives, when it gives one (0 means: up to the next start).
fn declared_length(bytes: &[u8]) -> Option<usize> {
    let length = u16::from_be_bytes([*bytes.get(4)?, *bytes.get(5)?]) as usize;
    (length != 0).then(|| 6 + length)
}

/// Takes the header off a collected PES packet and adds the unit to `complete`.
fn close(packet_identifier: u16, bytes: &[u8], complete: &mut Vec<AccessUnit>, counters: &mut Counters) {
    let end = declared_length(bytes).unwrap_or(bytes.len());
    // The start code 0 0 1, then the two marker bits of the optional header that audio streams have.
    let good = bytes.len() >= 9 && bytes.len() >= end && bytes[..3] == [0, 0, 1] && bytes[6] & 0xc0 == 0x80;
    let Some(data) = good.then(|| bytes.get(9 + bytes[8] as usize..end)).flatten() else {
        counters.damaged_units += 1;
        return;
    };
    let presentation_timestamp = (bytes[7] & 0x80 != 0 && bytes[8] >= 5).then(|| time_field(&bytes[9..14]));
    let decoding_timestamp = (bytes[7] & 0xc0 == 0xc0 && bytes[8] >= 10 && bytes.len() >= 19).then(|| time_field(&bytes[14..19]));
    complete.push(AccessUnit { packet_identifier, presentation_timestamp, decoding_timestamp, data: data.to_vec() });
}

/// The 33-bit time in the 5 bytes of a header field, without its marker bits.
fn time_field(field: &[u8]) -> u64 {
    ((field[0] as u64 >> 1) & 0x07) << 30 | (field[1] as u64) << 22 | (field[2] as u64 >> 1) << 15 | (field[3] as u64) << 7 | field[4] as u64 >> 1
}
