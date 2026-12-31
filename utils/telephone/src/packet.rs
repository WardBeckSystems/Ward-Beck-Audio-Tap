// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio packets of a call: RTP (Real-time Transport Protocol, RFC 3550) and the jitter buffer.

/// The bytes of one packet of G.722 or G.711, 20 milliseconds (codec.rs).
pub const FRAME_SAMPLES: usize = 160;
/// Packets held before the first one is played: 60 milliseconds.
const TARGET_PACKETS: usize = 3;
/// Packets held at most: 400 milliseconds. More means the far clock runs fast, or a burst: the oldest goes.
const MAXIMUM_PACKETS: usize = 20;

/// One received packet, the parts that a telephone line needs.
#[derive(Debug, PartialEq)]
pub struct Packet<'a> {
    pub payload_type: u8,
    pub sequence: u16,
    pub source: u32,
    pub payload: &'a [u8],
}

/// Makes a packet: version 2, no padding, no extension, no contributing sources.
pub fn build(payload_type: u8, sequence: u16, timestamp: u32, source: u32, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x80, payload_type & 0x7F];
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&timestamp.to_be_bytes());
    packet.extend_from_slice(&source.to_be_bytes());
    packet.extend_from_slice(payload);
    packet
}

/// Reads a packet. Gives None for anything that is not version 2 or that is cut short.
pub fn parse(data: &[u8]) -> Option<Packet<'_>> {
    if data.len() < 12 || data[0] >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * usize::from(data[0] & 0x0F);
    if data[0] & 0x10 != 0 {
        let length = data.get(start + 2..start + 4)?;
        start += 4 + 4 * usize::from(u16::from_be_bytes([length[0], length[1]]));
    }
    let mut end = data.len();
    if data[0] & 0x20 != 0 {
        end = end.checked_sub(usize::from(data[data.len() - 1]))?;
    }
    Some(Packet {
        payload_type: data[1] & 0x7F,
        sequence: u16::from_be_bytes([data[2], data[3]]),
        source: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
        payload: data.get(start..end)?,
    })
}

/// Puts the packets back in order and gives one every 20 milliseconds. A lost or late packet plays as nothing.
#[derive(Default)]
pub struct JitterBuffer {
    packets: std::collections::BTreeMap<u64, Vec<u8>>,
    /// The sender of the packets held: a new one starts the buffer again.
    source: Option<u32>,
    /// The highest sequence seen, counted past the 16 bit wrap.
    highest: u64,
    /// The next sequence to play; None while the buffer fills.
    next: Option<u64>,
    /// The packets in a row that came too late to play.
    late: usize,
}

impl JitterBuffer {
    /// Takes one packet in.
    pub fn push(&mut self, source: u32, sequence: u16, payload: &[u8]) {
        if self.source != Some(source) {
            *self = JitterBuffer { source: Some(source), highest: (1 << 32) + u64::from(sequence), ..Default::default() };
        }
        // the distance from the highest sequence, signed, so that 65535 -> 0 is one step forward
        let step = sequence.wrapping_sub(self.highest as u16) as i16;
        let extended = (self.highest as i64 + i64::from(step)) as u64;
        self.highest = self.highest.max(extended);
        if self.next.is_some_and(|next| extended < next) {
            self.late += 1;
            // A far side that starts its numbers again and keeps its source: without this, all it says is late until
            // its numbers catch up, at most 10 minutes. (RFC (Request for Comments) 3550 A.1 starts again too.)
            if self.late > MAXIMUM_PACKETS {
                self.source = None;
                self.push(source, sequence, payload);
            }
            return;
        }
        self.late = 0;
        self.packets.insert(extended, payload.to_vec());
        while self.packets.len() > MAXIMUM_PACKETS {
            self.packets.pop_first();
            self.next = self.next.and(self.packets.keys().next().copied());
        }
    }

    /// Gives the payload of the next 20 milliseconds, or None when there is nothing to play.
    pub fn pull(&mut self) -> Option<Vec<u8>> {
        if self.next.is_none() {
            if self.packets.len() < TARGET_PACKETS {
                return None;
            }
            self.next = self.packets.keys().next().copied();
        }
        let next = self.next?;
        if self.packets.is_empty() {
            // run dry: fill again before playing
            self.next = None;
            return None;
        }
        self.next = Some(next + 1);
        self.packets.remove(&next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_reads_back() {
        let data = build(8, 513, 160, 0x0102_0304, &[1, 2, 3]);
        assert_eq!(parse(&data), Some(Packet { payload_type: 8, sequence: 513, source: 0x0102_0304, payload: &[1, 2, 3] }));
        assert_eq!(parse(&data[..11]), None);
        assert_eq!(parse(&[0x00; 20]), None);
        // a padding count longer than the packet
        assert_eq!(parse(&[0xA0, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 200]), None);
    }

    #[test]
    fn order_is_restored_across_the_wrap_and_a_lost_packet_is_a_gap() {
        let mut buffer = JitterBuffer::default();
        for sequence in [65534u16, 0, 65535] {
            buffer.push(1, sequence, &[sequence as u8]);
        }
        buffer.push(1, 2, &[2]);
        let played: Vec<_> = (0..5).map(|_| buffer.pull()).collect();
        assert_eq!(played, [Some(vec![254]), Some(vec![255]), Some(vec![0]), None, Some(vec![2])]);
    }

    #[test]
    fn a_far_side_that_starts_its_numbers_again_is_heard_again() {
        let mut buffer = JitterBuffer::default();
        for sequence in 30_000..30_010u16 {
            buffer.push(1, sequence, &[1]);
            buffer.pull();
        }
        let heard = (0..50u16).filter(|sequence| {
            buffer.push(1, *sequence, &[2]);
            buffer.pull() == Some(vec![2])
        });
        assert!(heard.count() > 20, "half a second at most is lost");
    }

    #[test]
    fn a_packet_that_comes_twice_plays_once() {
        let mut buffer = JitterBuffer::default();
        for sequence in [1u16, 1, 2, 2, 3, 3, 1] {
            buffer.push(1, sequence, &[sequence as u8]);
        }
        let played: Vec<_> = (0..4).map(|_| buffer.pull()).collect();
        assert_eq!(played, [Some(vec![1]), Some(vec![2]), Some(vec![3]), None]);
    }

    #[test]
    fn it_fills_before_playing_drops_late_packets_and_stays_bounded() {
        let mut buffer = JitterBuffer::default();
        buffer.push(1, 10, &[10]);
        buffer.push(1, 11, &[11]);
        assert_eq!(buffer.pull(), None);
        buffer.push(1, 12, &[12]);
        assert_eq!(buffer.pull(), Some(vec![10]));
        buffer.push(1, 9, &[9]);
        assert_eq!(buffer.pull(), Some(vec![11]));
        for sequence in 13..100u16 {
            buffer.push(1, sequence, &[sequence as u8]);
        }
        assert_eq!(buffer.packets.len(), MAXIMUM_PACKETS);
        assert_eq!(buffer.pull(), Some(vec![80]));
    }
}
