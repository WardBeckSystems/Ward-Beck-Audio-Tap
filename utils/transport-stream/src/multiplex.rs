// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multiplexer: coded audio access units go in with their presentation times, and a constant rate transport
//! stream comes out, one packet at a time
//! ([XTM.WBSps.ca#275](https://github.com/WardBeckSystems/XTM.WBSps.ca/issues/275)).
//!
//! The time of a packet is its place in the stream: packet number × 188 bytes at the set bit rate. That one clock
//! gives the PCR (Program Clock Reference), the repetition of the programme tables, and the moment at which each
//! access unit may go. The presentation times that the caller gives are on the same clock, so audio that is stamped
//! from one sample count stays in step (lip-sync).
//!
//! Each programme has a PCR on its own packet identifier. The PAT (Program Association Table) and the PMTs (Program
//! Map Tables) repeat ten times a second. A slot with nothing to send carries a null packet. Splice cues go before the audio, at the time that the caller gives. The PES (Packetized
//! Elementary Stream) header of each unit carries its presentation time.

use std::collections::{BTreeSet, VecDeque};

use crate::cues::CueOutput;
use crate::sections::section_packets;
use crate::tables::{checksum, AudioCoding, CUE_REGISTRATION};
use crate::{header, NULL_PACKET_IDENTIFIER, PACKET_SIZE};

/// The bits of one packet.
pub(crate) const PACKET_BITS: u64 = PACKET_SIZE as u64 * 8;
/// Ticks of the system clock (27 megahertz) in one second.
pub(crate) const TICKS_PER_SECOND: u64 = 27_000_000;
/// The time between two sends of the programme tables, in system clock ticks (100 milliseconds).
const TABLES_INTERVAL: u64 = TICKS_PER_SECOND / 10;
/// The time between two clock references of a programme, in system clock ticks (30 milliseconds). Why: a
/// measurement analyser (ETSI (European Telecommunications Standards Institute) TR 101 290) wants one at least each
/// 40 milliseconds.
const CLOCK_INTERVAL: u64 = TICKS_PER_SECOND * 3 / 100;
/// A unit starts no earlier than this before its presentation time, in system clock ticks (60 milliseconds). Why:
/// a decoder holds only a few thousand bytes of audio.
const SEND_AHEAD: u64 = TICKS_PER_SECOND * 6 / 100;
/// A picture starts no earlier than this before its decoding time, in system clock ticks (700 milliseconds). Why: a
/// large picture needs many packets, and the video buffer of a decoder holds about this much.
const VIDEO_SEND_AHEAD: u64 = TICKS_PER_SECOND * 7 / 10;
/// The most units that wait on one stream.
const MOST_WAITING_UNITS: usize = 512;
/// The most bytes of pictures that wait on one video stream (64 mebibytes). Why: a picture has no limit of its own,
/// and 512 large ones from an encoder that is faster than the output rate would hold very much memory.
const MOST_WAITING_VIDEO_BYTES: usize = 64 * 1024 * 1024;
/// The longest section of a programme table that the standard allows, in bytes.
const LONGEST_SECTION: usize = 1024;

/// One audio stream to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamSetup {
    pub packet_identifier: u16,
    pub coding: AudioCoding,
    /// The ISO (International Organization for Standardization) 639 language code: three letters.
    pub language: Option<String>,
}

/// One programme to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramSetup {
    pub number: u16,
    pub map_packet_identifier: u16,
    /// The packet identifier of the PCR. It carries nothing else.
    pub clock_packet_identifier: u16,
    pub streams: Vec<StreamSetup>,
}

/// The whole transport stream to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    pub transport_stream_identifier: u16,
    /// The constant rate of the stream, null packets and all.
    pub bits_per_second: u64,
    pub programs: Vec<ProgramSetup>,
}

/// Why a unit was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushError {
    UnknownPacketIdentifier,
    /// Empty, or too long for the length field of its header.
    BadLength,
    /// The stream does not drain: the bit rate is too low for it.
    Full,
    /// Not a section of a splice cue, or its CRC (Cyclic Redundancy Check) is wrong.
    BadSection,
}

/// What the multiplexer did, counted from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MultiplexCounters {
    pub packets: u64,
    pub null_packets: u64,
    /// Units whose last packet left after their presentation time. Why: the decoder cannot play them on time.
    pub late_units: u64,
    /// Units thrown away unsent because their presentation time had passed.
    pub dropped_units: u64,
    /// Splice cues sent.
    pub cues: u64,
}

/// A unit that waits: its PES packet and its presentation time in system clock ticks.
struct Waiting {
    presentation: u64,
    bytes: Vec<u8>,
    /// Bytes already in transport packets.
    sent: usize,
}

struct Stream {
    packet_identifier: u16,
    /// `None`: video.
    coding: Option<AudioCoding>,
    counter: u8,
    queue: VecDeque<Waiting>,
    /// The earliest time of the next packet of this stream. Why: the input buffer of a decoder takes one packet
    /// identifier at a limited rate, so its packets must not come all together.
    next_time: u64,
}

impl Stream {
    /// How long before its time a unit may start, in system clock ticks.
    fn send_ahead(&self) -> u64 {
        if self.coding.is_some() { SEND_AHEAD } else { VIDEO_SEND_AHEAD }
    }

    /// The shortest time from one packet of this stream to the next, in system clock ticks.
    fn spacing(&self) -> u64 {
        if self.coding.is_none() {
            return 0; // video takes what the rate gives
        }
        // 2 megabits a second for compressed audio; PCM (Pulse Code Modulation) of eight channels needs more.
        let rate = if self.coding == Some(AudioCoding::Pcm302m) { 16_000_000 } else { 2_000_000 };
        PACKET_BITS * TICKS_PER_SECOND / rate
    }
}

/// The constant rate multiplexer of one transport stream.
pub struct Multiplexer {
    bits_per_second: u64,
    streams: Vec<Stream>,
    /// Clock packet identifier of each programme → the time of its next reference.
    clocks: Vec<(u16, u64)>,
    /// Packet identifier → its table section, and the continuity counter.
    tables: Vec<(u16, Vec<u8>, u8)>,
    tables_next_time: u64,
    /// Table packets that are ready to go.
    tables_waiting: VecDeque<[u8; PACKET_SIZE]>,
    counters: MultiplexCounters,
    setup: Setup,
    /// Programme number, packet identifier and stream type of each video stream.
    videos: Vec<(u16, u16, u8)>,
    cues: Vec<CueOutput>,
}

impl Multiplexer {
    /// Makes the multiplexer. The error says what is wrong with the setup.
    pub fn new(setup: &Setup) -> Result<Self, String> {
        check(setup)?;
        let tables = program_tables(setup, &[], &[])?;
        let streams = setup
            .programs
            .iter()
            .flat_map(|program| &program.streams)
            .map(|stream| Stream {
                packet_identifier: stream.packet_identifier,
                coding: Some(stream.coding),
                counter: 0,
                queue: VecDeque::new(),
                next_time: 0,
            })
            .collect();
        // What the tables and the clock references take must leave most of the rate to the audio.
        let table_packets: usize = tables.iter().map(|(_, section, _)| (section.len() + 1).div_ceil(PACKET_SIZE - 4)).sum();
        let overhead = (table_packets as u64 * 10 + setup.programs.len() as u64 * 34) * PACKET_BITS;
        if overhead * 2 > setup.bits_per_second {
            return Err(format!("the bit rate is too low: the tables and clock references alone take {overhead} bits a second"));
        }
        Ok(Self {
            bits_per_second: setup.bits_per_second,
            streams,
            clocks: setup.programs.iter().map(|program| (program.clock_packet_identifier, 0)).collect(),
            tables,
            tables_next_time: 0,
            tables_waiting: VecDeque::new(),
            counters: MultiplexCounters::default(),
            setup: setup.clone(),
            videos: Vec::new(),
            cues: Vec::new(),
        })
    }

    /// Adds a video stream (stream type 0x1b: H.264, 0x24: H.265) to a programme. The programme tables announce it
    /// from their next send.
    pub fn add_video(&mut self, program_number: u16, packet_identifier: u16, stream_type: u8) -> Result<(), String> {
        self.check_free(packet_identifier)?;
        if !self.setup.programs.iter().any(|program| program.number == program_number) || !matches!(stream_type, 0x1b | 0x24) {
            return Err("video: an unknown programme or stream type".into());
        }
        self.videos.push((program_number, packet_identifier, stream_type));
        if let Err(error) = self.renew_tables() {
            self.videos.pop();
            return Err(error);
        }
        self.streams.push(Stream { packet_identifier, coding: None, counter: 0, queue: VecDeque::new(), next_time: 0 });
        Ok(())
    }

    /// Adds a stream of splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 to a programme: stream type
    /// 0x86, with the registration "CUEI" on the programme. When the stream runs already, the programme table gets a new
    /// version and goes out at once, before the first cue.
    pub fn add_cues(&mut self, program_number: u16, packet_identifier: u16) -> Result<(), String> {
        self.check_free(packet_identifier)?;
        if !self.setup.programs.iter().any(|program| program.number == program_number) {
            return Err("cues: an unknown programme".into());
        }
        self.cues.push(CueOutput::new(program_number, packet_identifier));
        self.renew_tables().inspect_err(|_| {
            self.cues.pop();
        })
    }

    /// Takes one splice_info_section, whole and with its CRC (Cyclic Redundancy Check), for a stream of cues. It goes out
    /// at `send_time` (90 kilohertz ticks on the stream clock, [`Self::clock`]), or at once when that has passed. The times
    /// in the section are on the same clock, cut to 33 bits.
    pub fn push_cue(&mut self, packet_identifier: u16, send_time: u64, section: &[u8]) -> Result<(), PushError> {
        let output = self.cues.iter_mut().find(|output| output.packet_identifier == packet_identifier).ok_or(PushError::UnknownPacketIdentifier)?;
        output.push(send_time.saturating_mul(300), section)
    }

    /// Checks that nothing uses this packet identifier yet.
    fn check_free(&self, packet_identifier: u16) -> Result<(), String> {
        let used = self.setup.programs.iter().any(|program| {
            program.map_packet_identifier == packet_identifier
                || program.clock_packet_identifier == packet_identifier
                || program.streams.iter().any(|stream| stream.packet_identifier == packet_identifier)
        }) || self.videos.iter().any(|video| video.1 == packet_identifier)
            || self.cues.iter().any(|output| output.packet_identifier == packet_identifier);
        if used || !(0x20..NULL_PACKET_IDENTIFIER).contains(&packet_identifier) {
            return Err(format!("packet identifier {packet_identifier} is out of 32 to 8190 or used twice"));
        }
        Ok(())
    }

    /// Makes the programme tables again after a stream was added. The continuity counters go on. A table that changes
    /// after the first packet gets the next version number, or a receiver would not read it; it goes out at once.
    fn renew_tables(&mut self) -> Result<(), String> {
        let cues: Vec<(u16, u16)> = self.cues.iter().map(|output| (output.program_number, output.packet_identifier)).collect();
        let renewed = program_tables(&self.setup, &self.videos, &cues)?;
        let running = self.counters.packets > 0;
        for ((_, section, _), (_, new_section, _)) in self.tables.iter_mut().zip(renewed) {
            let version = section[5] >> 1 & 0x1f;
            let same_version = with_version(new_section, version);
            if same_version != *section {
                *section = if running { with_version(same_version, (version + 1) & 0x1f) } else { same_version };
            }
        }
        if running {
            self.tables_next_time = 0;
        }
        Ok(())
    }

    /// Takes one picture of a video stream with its presentation and decoding times, in 90 kilohertz ticks on the
    /// stream clock. Pictures come in decoding order.
    pub fn push_video(&mut self, packet_identifier: u16, presentation_time: u64, decoding_time: u64, data: &[u8]) -> Result<(), PushError> {
        let stream = self
            .streams
            .iter_mut()
            .find(|stream| stream.packet_identifier == packet_identifier && stream.coding.is_none())
            .ok_or(PushError::UnknownPacketIdentifier)?;
        if data.is_empty() {
            return Err(PushError::BadLength);
        }
        let waiting_bytes: usize = stream.queue.iter().map(|waiting| waiting.bytes.len()).sum();
        if stream.queue.len() >= MOST_WAITING_UNITS || waiting_bytes.saturating_add(data.len()) > MOST_WAITING_VIDEO_BYTES {
            return Err(PushError::Full);
        }
        // Stream identifier 0xe0: video stream 0. A length of 0: up to the next start, as video may.
        let mut bytes = vec![0, 0, 1, 0xe0, 0, 0, 0x84, 0xc0, 10];
        let mut presentation = timestamp(presentation_time);
        presentation[0] |= 0x30;
        let mut decoding = timestamp(decoding_time);
        decoding[0] = decoding[0] & 0x0f | 0x10;
        bytes.extend(presentation);
        bytes.extend(decoding);
        bytes.extend_from_slice(data);
        stream.queue.push_back(Waiting { presentation: decoding_time.saturating_mul(300), bytes, sent: 0 });
        Ok(())
    }

    /// The constant bit rate of the stream.
    pub fn bits_per_second(&self) -> u64 {
        self.bits_per_second
    }

    pub fn counters(&self) -> MultiplexCounters {
        self.counters
    }

    /// The time of the next packet on the stream clock, in 90 kilohertz ticks (not wrapped to 33 bits).
    pub fn clock(&self) -> u64 {
        self.time_of(self.counters.packets, 0) / 300
    }

    /// Takes one access unit (one or more whole coded frames) of a stream. `presentation_time` is the time to play
    /// it, in 90 kilohertz ticks on the stream clock ([`Self::clock`]); it must be ahead of the clock, by 100
    /// milliseconds for example. The units of one stream come in the order of their times.
    pub fn push(&mut self, packet_identifier: u16, presentation_time: u64, data: &[u8]) -> Result<(), PushError> {
        let stream = self
            .streams
            .iter_mut()
            .find(|stream| stream.packet_identifier == packet_identifier)
            .ok_or(PushError::UnknownPacketIdentifier)?;
        let coding = stream.coding.ok_or(PushError::UnknownPacketIdentifier)?;
        // The length field counts the 8 header bytes after it too.
        let length = u16::try_from(data.len() + 8).ok().filter(|_| !data.is_empty()).ok_or(PushError::BadLength)?;
        if stream.queue.len() >= MOST_WAITING_UNITS {
            return Err(PushError::Full);
        }
        let identifier = match coding {
            AudioCoding::Mpeg | AudioCoding::AacAdts | AudioCoding::AacLatm => 0xc0, // audio stream 0
            AudioCoding::Ac3 | AudioCoding::EnhancedAc3 | AudioCoding::Pcm302m => 0xbd, // private stream 1
        };
        let mut bytes = vec![0, 0, 1, identifier];
        bytes.extend(length.to_be_bytes());
        // Data alignment (the unit starts with a frame); a presentation time; 5 more header bytes.
        bytes.extend([0x84, 0x80, 5]);
        bytes.extend(timestamp(presentation_time));
        bytes.extend_from_slice(data);
        stream.queue.push_back(Waiting { presentation: presentation_time.saturating_mul(300), bytes, sent: 0 });
        Ok(())
    }

    /// Gives the next packet of the stream. It always gives one: a null packet when nothing is due.
    pub fn packet(&mut self) -> [u8; PACKET_SIZE] {
        let now = self.time_of(self.counters.packets, 0);
        self.drop_past_units(now);
        let packet = self
            .clock_packet(now)
            .or_else(|| self.table_packet(now))
            .or_else(|| self.cue_packet(now))
            .or_else(|| self.audio_packet(now))
            .unwrap_or_else(|| {
                self.counters.null_packets += 1;
                let mut packet = [0xff; PACKET_SIZE];
                packet[..4].copy_from_slice(&header(NULL_PACKET_IDENTIFIER, false, 0x10));
                packet
            });
        self.counters.packets += 1;
        packet
    }

    /// Throws away the units that have not started and are past their time: they cannot be played any more.
    fn drop_past_units(&mut self, now: u64) {
        for stream in &mut self.streams {
            while stream.queue.front().is_some_and(|unit| unit.sent == 0 && unit.presentation < now) {
                stream.queue.pop_front();
                self.counters.dropped_units += 1;
            }
        }
    }

    /// The time of a byte of a packet, in system clock ticks.
    fn time_of(&self, packet_number: u64, byte: u64) -> u64 {
        let bits = (packet_number as u128 * PACKET_SIZE as u128 + byte as u128) * 8;
        (bits * TICKS_PER_SECOND as u128 / self.bits_per_second as u128) as u64
    }

    fn clock_packet(&mut self, now: u64) -> Option<[u8; PACKET_SIZE]> {
        // The last byte of the base of the reference is byte 10 of the packet: that is the moment it names.
        let reference = self.time_of(self.counters.packets, 10);
        let (packet_identifier, next_time) = self.clocks.iter_mut().find(|(_, next_time)| *next_time <= now)?;
        *next_time = now + CLOCK_INTERVAL;
        let base = (reference / 300) & 0x1_ffff_ffff;
        let extension = reference % 300;
        let mut packet = [0xff; PACKET_SIZE];
        // An adaptation field alone: the continuity counter stays.
        packet[..4].copy_from_slice(&header(*packet_identifier, false, 0x20));
        packet[4] = (PACKET_SIZE - 5) as u8;
        packet[5] = 0x10; // a clock reference follows
        let field = (base << 15) | (0x3f << 9) | extension;
        packet[6..12].copy_from_slice(&field.to_be_bytes()[2..]);
        Some(packet)
    }

    fn table_packet(&mut self, now: u64) -> Option<[u8; PACKET_SIZE]> {
        if self.tables_waiting.is_empty() && self.tables_next_time <= now {
            self.tables_next_time = now + TABLES_INTERVAL;
            for (packet_identifier, section, counter) in &mut self.tables {
                self.tables_waiting.extend(section_packets(*packet_identifier, section, counter));
            }
        }
        self.tables_waiting.pop_front()
    }

    /// The next packet of a splice cue that may go now. The tables go before it, so a receiver knows its packet identifier.
    fn cue_packet(&mut self, now: u64) -> Option<[u8; PACKET_SIZE]> {
        let (packet, is_last) = self.cues.iter_mut().find_map(|output| output.packet(now))?;
        self.counters.cues += u64::from(is_last);
        Some(packet)
    }

    /// The next packet of the unit that must be played first, of those that may go now.
    fn audio_packet(&mut self, now: u64) -> Option<[u8; PACKET_SIZE]> {
        let stream = self
            .streams
            .iter_mut()
            .filter(|stream| stream.next_time <= now)
            .filter(|stream| stream.queue.front().is_some_and(|unit| unit.sent > 0 || unit.presentation <= now + stream.send_ahead()))
            .min_by_key(|stream| stream.queue.front().map(|unit| unit.presentation))?;
        stream.next_time = now + stream.spacing();
        let unit = stream.queue.front_mut()?;
        let start = unit.sent == 0;
        let length = (unit.bytes.len() - unit.sent).min(PACKET_SIZE - 4);
        let stuffing = PACKET_SIZE - 4 - length;
        let mut packet = [0xff; PACKET_SIZE];
        let control = if stuffing == 0 { 0x10 } else { 0x30 };
        packet[..4].copy_from_slice(&header(stream.packet_identifier, start, control | stream.counter));
        if stuffing > 0 {
            packet[4] = stuffing as u8 - 1;
            if stuffing > 1 {
                packet[5] = 0;
            }
        }
        packet[4 + stuffing..].copy_from_slice(&unit.bytes[unit.sent..unit.sent + length]);
        unit.sent += length;
        stream.counter = (stream.counter + 1) & 0x0f;
        if unit.sent == unit.bytes.len() {
            if unit.presentation < now {
                self.counters.late_units += 1;
            }
            stream.queue.pop_front();
        }
        Some(packet)
    }
}

/// Checks a setup. Why: a wrong packet identifier gives a stream that no decoder reads.
fn check(setup: &Setup) -> Result<(), String> {
    if !(1..=1_000_000_000).contains(&setup.bits_per_second) {
        return Err("the bit rate must be from 1 to 1000000000 bits a second".into());
    }
    if setup.programs.is_empty() {
        return Err("there is no programme".into());
    }
    let mut numbers = BTreeSet::new();
    let mut identifiers = BTreeSet::new();
    for program in &setup.programs {
        if program.number == 0 || !numbers.insert(program.number) {
            return Err(format!("programme number {} is 0 or used twice", program.number));
        }
        if program.streams.is_empty() {
            return Err(format!("programme {} has no stream", program.number));
        }
        let own = [program.map_packet_identifier, program.clock_packet_identifier];
        for identifier in own.into_iter().chain(program.streams.iter().map(|stream| stream.packet_identifier)) {
            // 0 to 31 belong to the standard tables; 8191 is the null packet.
            if !(0x20..NULL_PACKET_IDENTIFIER).contains(&identifier) || !identifiers.insert(identifier) {
                return Err(format!("packet identifier {identifier} is out of 32 to 8190 or used twice"));
            }
        }
        for language in program.streams.iter().filter_map(|stream| stream.language.as_ref()) {
            if language.len() != 3 || !language.bytes().all(|letter| letter.is_ascii_alphabetic()) {
                return Err(format!("language {language:?} is not a code of three letters"));
            }
        }
    }
    Ok(())
}

/// The stream_type byte of the PMT.
fn stream_type(coding: AudioCoding) -> u8 {
    match coding {
        AudioCoding::Mpeg => 0x03,
        AudioCoding::AacAdts => 0x0f,
        AudioCoding::AacLatm => 0x11,
        AudioCoding::Ac3 => 0x81,
        AudioCoding::EnhancedAc3 => 0x87,
        AudioCoding::Pcm302m => 0x06, // private data: the registration says what it is
    }
}

/// The descriptors of a stream in the PMT: the registration and the language.
fn descriptors(stream: &StreamSetup) -> Vec<u8> {
    let mut bytes = Vec::new();
    let registration: Option<&[u8; 4]> = match stream.coding {
        AudioCoding::Ac3 => Some(b"AC-3"),
        AudioCoding::EnhancedAc3 => Some(b"EAC3"),
        AudioCoding::Pcm302m => Some(b"BSSD"),
        _ => None,
    };
    if let Some(registration) = registration {
        bytes.extend([0x05, 4]);
        bytes.extend(registration);
    }
    if let Some(language) = &stream.language {
        bytes.extend([0x0a, 4]);
        bytes.extend(language.bytes());
        bytes.push(0); // the audio type: not stated
    }
    bytes
}

/// The PAT and the PMT of each programme, as (packet identifier, section, continuity counter). `cues` holds the programme
/// number and the packet identifier of each stream of splice cues.
fn program_tables(setup: &Setup, videos: &[(u16, u16, u8)], cues: &[(u16, u16)]) -> Result<Vec<(u16, Vec<u8>, u8)>, String> {
    let mut entries = Vec::new();
    for program in &setup.programs {
        entries.extend(program.number.to_be_bytes());
        entries.extend(thirteen_bits(program.map_packet_identifier));
    }
    let mut tables = vec![(0, section(0x00, setup.transport_stream_identifier, &entries)?, 0)];
    for program in &setup.programs {
        let mut body = Vec::new();
        body.extend(thirteen_bits(program.clock_packet_identifier));
        let own_cues: Vec<u16> = cues.iter().filter(|cue| cue.0 == program.number).map(|cue| cue.1).collect();
        if own_cues.is_empty() {
            body.extend([0xf0, 0x00]); // no programme information
        } else {
            body.extend([0xf0, 0x06, 0x05, 4]); // a registration
            body.extend(CUE_REGISTRATION);
        }
        for video in videos.iter().filter(|video| video.0 == program.number) {
            body.push(video.2);
            body.extend(thirteen_bits(video.1));
            body.extend([0xf0, 0x00]);
        }
        for stream in &program.streams {
            let descriptors = descriptors(stream);
            body.push(stream_type(stream.coding));
            body.extend(thirteen_bits(stream.packet_identifier));
            body.extend([0xf0, descriptors.len() as u8]);
            body.extend(descriptors);
        }
        for packet_identifier in own_cues {
            body.push(0x86);
            body.extend(thirteen_bits(packet_identifier));
            body.extend([0xf0, 0x00]); // no cue_identifier_descriptor: every command may come
        }
        tables.push((program.map_packet_identifier, section(0x02, program.number, &body)?, 0));
    }
    Ok(tables)
}

/// Makes a table section with its CRC (Cyclic Redundancy Check).
fn section(table_identifier: u8, table_identifier_extension: u16, body: &[u8]) -> Result<Vec<u8>, String> {
    let length = 5 + body.len() + 4;
    if 3 + length > LONGEST_SECTION {
        return Err("too many programmes or streams for one programme table".into());
    }
    let [high, low] = table_identifier_extension.to_be_bytes();
    // Version 0, in force now; section 0 of 0.
    let mut section = vec![table_identifier, 0xb0 | (length >> 8) as u8, length as u8, high, low, 0xc1, 0, 0];
    section.extend_from_slice(body);
    section.extend(checksum(&section).to_be_bytes());
    Ok(section)
}

/// Gives the section with this version number, and its new CRC (Cyclic Redundancy Check).
fn with_version(mut section: Vec<u8>, version: u8) -> Vec<u8> {
    section[5] = section[5] & 0xc1 | version << 1;
    section.truncate(section.len() - 4);
    section.extend(checksum(&section).to_be_bytes());
    section
}

/// A 13-bit packet identifier in two bytes, the three spare bits set.
fn thirteen_bits(packet_identifier: u16) -> [u8; 2] {
    (0xe000 | packet_identifier).to_be_bytes()
}

/// The 5 bytes of a presentation time in a PES header: 33 bits with marker bits between.
fn timestamp(time: u64) -> [u8; 5] {
    [
        0x21 | (((time >> 30) & 7) as u8) << 1,
        (time >> 22) as u8,
        ((time >> 14) as u8) | 1,
        (time >> 7) as u8,
        ((time << 1) as u8) | 1,
    ]
}
