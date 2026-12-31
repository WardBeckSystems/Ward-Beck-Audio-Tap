// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MPEG-TS (Moving Picture Experts Group Transport Stream) both ways, for audio.
//!
//! In: the demultiplexer gives the programmes of a stream, the elementary streams of each programme, and the audio
//! access units with their presentation times
//! ([XTM.WBSps.ca#268](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/268)).
//! Out: the [`Multiplexer`] makes a constant rate stream from audio access units, and the [`Sender`] puts it on the
//! network ([XTM.WBSps.ca#275](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/275)).
//!
//! The demultiplexer takes bytes and gives bytes: no network, no decoder. A receiver pushes the data as it arrives, in pieces of
//! any size. Every audio stream that the tables announce is collected, or only the packet identifiers chosen with
//! [`Demultiplexer::choose`].
//!
//! The input comes from a network, so no field is trusted: lengths are checked and the collected data has a limit.
//! Scrambled packets are counted and dropped (there is no descrambler).
//!
//! Splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 are read when they are asked for
//! ([`Demultiplexer::collect_cues`]) and sent with [`Multiplexer::push_cue`].
//!
//! Files: lib.rs (packets, synchronisation, continuity), sections.rs (table sections in packets), tables.rs (the programme tables), cues.rs (the splice cues), units.rs (the packetized
//! elementary streams), loudness.rs (the audio meters), forward_error_correction.rs (the repair datagrams of the output), multiplex.rs (the multiplexer), uncompressed.rs (uncompressed audio), send.rs (the network
//! output), receive.rs (the network input: order, two paths, repairs), monitor.rs (the error counts).

mod cues;
mod forward_error_correction;
pub mod loudness;
mod monitor;
mod multiplex;
mod receive;
mod sections;
mod uncompressed;
mod send;
mod tables;
mod units;

use std::collections::{BTreeMap, BTreeSet};

use sections::SectionAssembler;
use wbs_scte35::SpliceInformationSection;

pub use cues::{signed_ticks, Cue};
pub use forward_error_correction::Protector;
pub use multiplex::{MultiplexCounters, Multiplexer, ProgramSetup, PushError, Setup, StreamSetup};
pub use monitor::{Monitor, MonitorCounters};
pub use receive::{ReceiveCounters, Receiver};
pub use uncompressed::{unpack_uncompressed, UncompressedAudio, UncompressedSamples};
pub use send::{Destination, Sender};
pub use tables::{AudioCoding, ElementaryStream, Program};
pub use units::AccessUnit;

/// The size of a transport stream packet, in bytes.
pub const PACKET_SIZE: usize = 188;
/// The first byte of every packet.
const SYNCHRONISATION_BYTE: u8 = 0x47;
/// The packet identifier of the stuffing packets. Why: they carry nothing and their counter has no meaning.
const NULL_PACKET_IDENTIFIER: u16 = 0x1fff;

/// What went wrong in the stream, counted from the start. Why: the lock and error lamps and the control protocols
/// read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Good packets read.
    pub packets: u64,
    /// The times that the packet boundary was lost.
    pub synchronisation_losses: u64,
    /// Packets that an earlier device marked as damaged (transport error indicator).
    pub transport_errors: u64,
    /// Breaks in the continuity counter of a packet identifier: packets were lost or out of order.
    pub continuity_errors: u64,
    /// Packets sent twice. The second one is dropped.
    pub duplicate_packets: u64,
    /// Scrambled packets, dropped.
    pub scrambled_packets: u64,
    /// Table sections with a wrong CRC (Cyclic Redundancy Check).
    pub checksum_errors: u64,
    /// Audio access units thrown away because a part was missing or wrong.
    pub damaged_units: u64,
    /// Sections of splice cues that can be read.
    pub cues: u64,
    /// Sections of splice cues with a wrong CRC, with a part missing, or that cannot be read.
    pub damaged_cues: u64,
}

/// The demultiplexer of one transport stream.
#[derive(Default)]
pub struct Demultiplexer {
    /// Bytes that do not yet make a whole packet.
    waiting: Vec<u8>,
    /// True while the packet boundary is known.
    locked: bool,
    /// Packet identifier → its last continuity counter.
    continuity: BTreeMap<u16, u8>,
    tables: tables::Tables,
    units: units::Units,
    /// The packet identifiers to collect. `None`: every audio stream.
    chosen: Option<BTreeSet<u16>>,
    video: bool,
    cues_wanted: bool,
    cue_sections: SectionAssembler,
    cues: Vec<Cue>,
    /// Packet identifier → its last PCR (Program Clock Reference), in 90 kilohertz ticks.
    clocks: BTreeMap<u16, u64>,
    counters: Counters,
}

impl Demultiplexer {
    /// Makes an empty demultiplexer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Collects only these packet identifiers, or (with `None`) every audio stream.
    pub fn choose(&mut self, packet_identifiers: Option<BTreeSet<u16>>) {
        self.chosen = packet_identifiers;
        let chosen = &self.chosen;
        self.units.retain(|packet_identifier| chosen.as_ref().is_none_or(|set| set.contains(&packet_identifier)));
    }

    /// The programmes that the tables announce, in the order of their programme numbers.
    pub fn programs(&self) -> Vec<Program> {
        self.tables.programs()
    }

    /// Collects the video streams (H.264 and H.265) too. Why: the output passes the picture of an outside encoder on.
    pub fn collect_video(&mut self) {
        self.video = true;
    }

    /// Collects the splice cues too: take them with [`Self::take_cues`] after each push.
    pub fn collect_cues(&mut self) {
        self.cues_wanted = true;
    }

    /// Gives the splice cues that came since the last call, in their order.
    pub fn take_cues(&mut self) -> Vec<Cue> {
        std::mem::take(&mut self.cues)
    }

    /// The error counters.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Reads the next piece of the stream and gives the access units that are now complete.
    pub fn push(&mut self, data: &[u8]) -> Vec<AccessUnit> {
        self.waiting.extend_from_slice(data);
        let bytes = std::mem::take(&mut self.waiting);
        let mut complete = Vec::new();
        let mut position = 0;
        while bytes.len() - position >= PACKET_SIZE {
            if self.locked && bytes[position] != SYNCHRONISATION_BYTE {
                self.locked = false;
                self.counters.synchronisation_losses += 1;
            }
            if !self.locked {
                // A boundary is found when two packets one after the other start with the synchronisation byte.
                if bytes.len() - position <= PACKET_SIZE {
                    break;
                }
                if bytes[position] != SYNCHRONISATION_BYTE || bytes[position + PACKET_SIZE] != SYNCHRONISATION_BYTE {
                    position += 1;
                    continue;
                }
                self.locked = true;
            }
            self.packet(&bytes[position..position + PACKET_SIZE], &mut complete);
            position += PACKET_SIZE;
        }
        self.waiting = bytes[position..].to_vec();
        complete
    }

    /// Ends the stream: reads a last lone packet and gives the units that only the end of the stream completes.
    pub fn finish(&mut self) -> Vec<AccessUnit> {
        let mut complete = Vec::new();
        let bytes = std::mem::take(&mut self.waiting);
        if bytes.len() == PACKET_SIZE && bytes[0] == SYNCHRONISATION_BYTE {
            self.packet(&bytes, &mut complete);
        }
        self.units.finish(&mut complete, &mut self.counters);
        self.locked = false;
        self.continuity.clear();
        complete
    }

    /// Reads one packet.
    fn packet(&mut self, packet: &[u8], complete: &mut Vec<AccessUnit>) {
        if packet[1] & 0x80 != 0 {
            self.counters.transport_errors += 1;
            return;
        }
        self.counters.packets += 1;
        let packet_identifier = u16::from_be_bytes([packet[1] & 0x1f, packet[2]]);
        if packet_identifier == NULL_PACKET_IDENTIFIER {
            return;
        }
        if let Some(clock) = clock_reference(packet) {
            self.clocks.insert(packet_identifier, clock / 300);
        }
        let has_payload = packet[3] & 0x10 != 0;
        // the counter does not move without a payload
        if !has_payload || !self.continues(packet_identifier, packet) {
            return;
        }
        if packet[3] & 0xc0 != 0 {
            self.counters.scrambled_packets += 1;
            self.units.discard(packet_identifier, &mut self.counters);
            self.discard_cue(packet_identifier);
            return;
        }
        let has_adaptation_field = packet[3] & 0x20 != 0;
        let payload_start = if has_adaptation_field { 5 + packet[4] as usize } else { 4 };
        let Some(payload) = packet.get(payload_start..).filter(|payload| !payload.is_empty()) else { return };
        self.payload(packet_identifier, packet[1] & 0x40 != 0, payload, complete);
    }

    /// Checks the continuity counter of a packet with a payload. False: the packet was sent twice, and this is the second.
    fn continues(&mut self, packet_identifier: u16, packet: &[u8]) -> bool {
        // A new time base or a splice: the sender says that the counter jumps here.
        let discontinuity = packet[3] & 0x20 != 0 && packet[4] > 0 && packet[5] & 0x80 != 0;
        let counter = packet[3] & 0x0f;
        let Some(last) = self.continuity.insert(packet_identifier, counter).filter(|_| !discontinuity) else { return true };
        if counter == last {
            self.counters.duplicate_packets += 1;
            return false;
        }
        if counter != (last + 1) & 0x0f {
            self.counters.continuity_errors += 1;
            self.tables.discard(packet_identifier);
            self.units.discard(packet_identifier, &mut self.counters);
            self.discard_cue(packet_identifier);
        }
        true
    }

    /// Reads the payload of one packet: a table, a splice cue or a part of a unit.
    fn payload(&mut self, packet_identifier: u16, unit_start: bool, payload: &[u8], complete: &mut Vec<AccessUnit>) {
        if self.tables.carries(packet_identifier) {
            if self.tables.read(packet_identifier, unit_start, payload, &mut self.counters) {
                let (tables, video) = (&self.tables, self.video);
                self.units.retain(|collected| tables.is_audio(collected) || video && tables.is_video(collected));
                self.cue_sections.retain(|collected| tables.is_cues(collected));
            }
        } else if self.tables.is_audio(packet_identifier) && self.chosen.as_ref().is_none_or(|set| set.contains(&packet_identifier))
            || self.video && self.tables.is_video(packet_identifier)
        {
            self.units.read(packet_identifier, unit_start, payload, complete, &mut self.counters);
        } else if self.cues_wanted && self.tables.is_cues(packet_identifier) {
            for section in self.cue_sections.read(packet_identifier, unit_start, payload) {
                self.cue(packet_identifier, section);
            }
        }
    }

    /// Reads one whole section of a cue packet identifier.
    fn cue(&mut self, packet_identifier: u16, section: Vec<u8>) {
        let contents = SpliceInformationSection::decode(&section);
        match contents {
            Ok(_) => self.counters.cues += 1,
            Err(_) => self.counters.damaged_cues += 1,
        }
        let (programs, clock_packet_identifier) = self.tables.cue_programs(packet_identifier);
        let stream_time = clock_packet_identifier.and_then(|clock| self.clocks.get(&clock)).copied();
        self.cues.push(Cue { packet_identifier, programs, stream_time, section, contents });
    }

    /// Forgets the part of a cue after a lost or unreadable packet.
    fn discard_cue(&mut self, packet_identifier: u16) {
        if self.cue_sections.discard(packet_identifier) {
            self.counters.damaged_cues += 1;
        }
    }
}

/// Gives the PCR (Program Clock Reference) of a packet, when it has one, in ticks of 27 megahertz.
pub(crate) fn clock_reference(packet: &[u8]) -> Option<u64> {
    if packet[3] & 0x20 == 0 || packet[4] < 7 || packet[5] & 0x10 == 0 {
        return None;
    }
    let field = &packet[6..12];
    let base = u64::from(u32::from_be_bytes([field[0], field[1], field[2], field[3]])) << 1 | u64::from(field[4] >> 7);
    Some(base * 300 + (u64::from(field[4] & 1) << 8 | u64::from(field[5])))
}

/// The 4 bytes at the head of a packet. `control` holds the adaptation and payload bits and the continuity counter.
fn header(packet_identifier: u16, unit_start: bool, control: u8) -> [u8; 4] {
    let [high, low] = packet_identifier.to_be_bytes();
    [SYNCHRONISATION_BYTE, high | if unit_start { 0x40 } else { 0 }, low, control]
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod multiplex_tests;
#[cfg(test)]
mod cue_tests;
