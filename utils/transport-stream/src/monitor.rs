// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The error counts of ETSI (European Telecommunications Standards Institute) TR 101 290, priorities 1 and 2, that the
//! packets and their arrival times give. The counts that need the packet lock, the continuity counter, the transport
//! error bit and the CRC (Cyclic Redundancy Check) are the demultiplexer's own ([`crate::Counters`]).
//!
//! | TR 101 290 | here |
//! |---|---|
//! | 1.2 Sync_byte_error | `synchronisation_byte_errors` |
//! | 1.3 PAT_error | `program_association_errors`: no PAT (Program Association Table) for half a second, or its packets scrambled or with another table |
//! | 1.5 PMT_error | `program_map_errors`: an announced PMT (Program Map Table) missing for half a second, or scrambled |
//! | 1.6 PID_error | `packet_identifier_errors`: an announced elementary stream missing for 5 seconds |
//! | 2.3 PCR_error | `clock_errors`: two PCR (Program Clock Reference) values more than 100 milliseconds apart, or going back, without the discontinuity bit |
//! | 2.5 PTS_error | `presentation_time_errors`: two presentation times of a stream more than 700 milliseconds apart |
//!
//! Each missing item is counted once, and again only after it was seen again.

use std::collections::BTreeMap;

use crate::{Program, PACKET_SIZE};

/// The longest a table may stay away, seconds.
const TABLE_SILENCE: f64 = 0.5;
/// The longest an elementary stream may stay away, seconds.
const STREAM_SILENCE: f64 = 5.0;
/// The longest step of the PCR in its 27 megahertz ticks: 100 milliseconds (ISO (International Organization for
/// Standardization) 13818-1).
const CLOCK_STEP: u64 = 27_000 * 100;
/// The longest step of a presentation time, 90 kilohertz ticks: 700 milliseconds.
const PRESENTATION_STEP: u64 = 90 * 700;

/// The counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonitorCounters {
    pub synchronisation_byte_errors: u64,
    pub program_association_errors: u64,
    pub program_map_errors: u64,
    pub packet_identifier_errors: u64,
    pub clock_errors: u64,
    pub presentation_time_errors: u64,
}

/// One item that must keep coming.
struct Watched {
    seen: f64,
    missing: bool,
}

/// The monitor of one stream. The caller gives whole packets, as the datagrams carry them.
#[derive(Default)]
pub struct Monitor {
    started: Option<f64>,
    seen: BTreeMap<u16, Watched>,
    clocks: BTreeMap<u16, u64>,
    presentation: BTreeMap<u16, u64>,
    counters: MonitorCounters,
}

impl Monitor {
    pub fn counters(&self) -> MonitorCounters {
        self.counters
    }

    /// Reads the packets of one datagram that came at `now` (seconds).
    pub fn observe(&mut self, datagram: &[u8], programs: &[Program], now: f64) {
        self.started.get_or_insert(now);
        for packet in datagram.chunks_exact(PACKET_SIZE) {
            if packet[0] != 0x47 {
                self.counters.synchronisation_byte_errors += 1;
                continue;
            }
            let packet_identifier = u16::from_be_bytes([packet[1] & 0x1f, packet[2]]);
            let scrambled = packet[3] & 0xc0 != 0;
            let is_map = programs.iter().any(|program| program.map_packet_identifier == packet_identifier);
            let adaptation = packet[3] & 0x20 != 0;
            let start = if adaptation { 5 + packet[4] as usize } else { 4 };
            let unit_start = packet[1] & 0x40 != 0 && packet[3] & 0x10 != 0;
            if scrambled && packet_identifier == 0 {
                self.counters.program_association_errors += 1;
                continue;
            }
            if scrambled && is_map {
                self.counters.program_map_errors += 1;
                continue;
            }
            if packet_identifier == 0 && unit_start && packet.get(start).and_then(|pointer| packet.get(start + 1 + *pointer as usize)).is_some_and(|table| *table != 0) {
                self.counters.program_association_errors += 1;
                continue;
            }
            self.seen.insert(packet_identifier, Watched { seen: now, missing: false });
            if adaptation && packet[4] >= 7 && packet[5] & 0x10 != 0 {
                let field = &packet[6..12];
                let base = u64::from(u32::from_be_bytes([field[0], field[1], field[2], field[3]])) << 1 | u64::from(field[4] >> 7);
                let clock = base * 300 + (u64::from(field[4] & 1) << 8 | u64::from(field[5]));
                if let Some(last) = self.clocks.insert(packet_identifier, clock) {
                    let step = clock.wrapping_sub(last);
                    if packet[5] & 0x80 == 0 && (clock < last || step > CLOCK_STEP) {
                        self.counters.clock_errors += 1;
                    }
                }
            }
        }
    }

    /// Takes the presentation time of an access unit (90 kilohertz ticks).
    pub fn presentation(&mut self, packet_identifier: u16, time: u64) {
        if let Some(last) = self.presentation.insert(packet_identifier, time) {
            // the difference either way round the 33-bit counter: frames may come a little out of order
            let step = time.wrapping_sub(last) & 0x1_ffff_ffff;
            if step.min(0x2_0000_0000 - step) > PRESENTATION_STEP {
                self.counters.presentation_time_errors += 1;
            }
        }
    }

    /// Counts what has stayed away too long. Call it a few times a second.
    pub fn check(&mut self, programs: &[Program], now: f64) {
        let Some(started) = self.started else { return };
        let mut watch = |packet_identifier: u16, limit: f64, count: &mut u64| {
            let item = self.seen.entry(packet_identifier).or_insert(Watched { seen: started, missing: false });
            if !item.missing && now - item.seen > limit {
                item.missing = true;
                *count += 1;
            }
        };
        watch(0, TABLE_SILENCE, &mut self.counters.program_association_errors);
        for program in programs {
            watch(program.map_packet_identifier, TABLE_SILENCE, &mut self.counters.program_map_errors);
            for stream in &program.streams {
                watch(stream.packet_identifier, STREAM_SILENCE, &mut self.counters.packet_identifier_errors);
            }
        }
    }
}

#[cfg(test)]
#[path = "monitor_tests.rs"]
mod tests;
