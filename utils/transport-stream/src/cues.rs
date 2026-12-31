// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 in a transport stream, both ways
//! ([tools issue 199](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/199)). The crate wbs-scte35
//! reads and writes the section itself; this file is about its place in the stream.
//!
//! In: a [`Cue`] is a section from a cue packet identifier, with the clock of its programme when it came.
//! Out: a [`CueOutput`] holds the sections until their time and puts them in packets.

use std::collections::VecDeque;

use wbs_scte35::{DecodeError, SpliceInformationSection, TABLE_IDENTIFIER, TIME_MASK};

use crate::multiplex::{PushError, PACKET_BITS, TICKS_PER_SECOND};
use crate::sections::section_packets;
use crate::tables::checksum;
use crate::PACKET_SIZE;

/// The most sections that wait on one packet identifier.
const MOST_WAITING_CUES: usize = 64;
/// The bit rate at which the packets of cues go out. Why: ISO (International Organization for Standardization) 13818-1
/// drains the buffer of sections in a decoder at 1 megabit a second.
const CUE_BITS_PER_SECOND: u64 = 1_000_000;

/// The difference from one time to another of the 33-bit clock, the short way round: from -2^32 to 2^32 ticks.
pub fn signed_ticks(from: u64, to: u64) -> i64 {
    let difference = (to.wrapping_sub(from) & TIME_MASK) as i64;
    if difference > (TIME_MASK >> 1) as i64 { difference - (TIME_MASK + 1) as i64 } else { difference }
}

/// One cue that came in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub packet_identifier: u16,
    /// The programmes that name this packet identifier.
    pub programs: Vec<u16>,
    /// The time in the stream at which the cue came, in 90 kilohertz ticks (33 bits): the last PCR (Program Clock
    /// Reference) of the first of these programmes, so it can be up to 100 milliseconds early. `None`: no PCR yet.
    pub stream_time: Option<u64>,
    /// The section as sent.
    pub section: Vec<u8>,
    /// What the section says, or why it cannot be used (the CRC (Cyclic Redundancy Check) is wrong, for example).
    pub contents: Result<SpliceInformationSection, DecodeError>,
}

impl Cue {
    /// The time from the arrival of the cue to its splice, in 90 kilohertz ticks. Negative: the splice time had passed.
    pub fn ticks_to_splice(&self) -> Option<i64> {
        Some(signed_ticks(self.stream_time?, self.contents.as_ref().ok()?.splice_time()?))
    }
}

/// The cue packet identifier of one programme that is sent.
pub(crate) struct CueOutput {
    pub(crate) program_number: u16,
    pub(crate) packet_identifier: u16,
    counter: u8,
    /// (the earliest time to send, in system clock ticks; the section), in the order of the times
    waiting: VecDeque<(u64, Vec<u8>)>,
    /// The packets of the section that is being sent.
    packets: VecDeque<[u8; PACKET_SIZE]>,
    /// The earliest time of the next packet.
    next_time: u64,
}

impl CueOutput {
    pub(crate) fn new(program_number: u16, packet_identifier: u16) -> Self {
        Self { program_number, packet_identifier, counter: 0, waiting: VecDeque::new(), packets: VecDeque::new(), next_time: 0 }
    }

    /// Takes one whole section, to send at `send_time` (system clock ticks) or as soon as possible after it.
    pub(crate) fn push(&mut self, send_time: u64, section: &[u8]) -> Result<(), PushError> {
        if section.first() != Some(&TABLE_IDENTIFIER) || section.len() > 4096 || checksum(section) != 0 {
            return Err(PushError::BadSection);
        }
        if self.waiting.len() >= MOST_WAITING_CUES {
            return Err(PushError::Full);
        }
        let place = self.waiting.partition_point(|(time, _)| *time <= send_time);
        self.waiting.insert(place, (send_time, section.to_vec()));
        Ok(())
    }

    /// Gives the next packet when one may go at `now`, and tells if it ends its section.
    pub(crate) fn packet(&mut self, now: u64) -> Option<([u8; PACKET_SIZE], bool)> {
        if self.next_time > now {
            return None;
        }
        if self.packets.is_empty() && self.waiting.front().is_some_and(|(time, _)| *time <= now) {
            let (_, section) = self.waiting.pop_front()?;
            self.packets.extend(section_packets(self.packet_identifier, &section, &mut self.counter));
        }
        let packet = self.packets.pop_front()?;
        self.next_time = now + PACKET_BITS * TICKS_PER_SECOND / CUE_BITS_PER_SECOND;
        Some((packet, self.packets.is_empty()))
    }
}
