// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The programme tables: the PAT (Program Association Table) names the programmes, and the PMT (Program Map Table)
//! of each programme names its elementary streams. A table section ends with a CRC (Cyclic Redundancy Check).

use std::collections::BTreeMap;

use crate::sections::{twelve_bits, SectionAssembler};
use crate::Counters;

/// The packet identifier of the PAT.
const ASSOCIATION_PACKET_IDENTIFIER: u16 = 0;
/// The most programmes that are kept, the lowest numbers first. Why: the tables can name 65 535 of them, and each
/// packet looks through all; a real stream has some tens.
pub(crate) const MOST_PROGRAMS: usize = 256;
/// The most elementary streams of one programme that are kept.
pub(crate) const MOST_STREAMS_OF_A_PROGRAM: usize = 128;

/// The registration of a programme with splice cues: SCTE (Society of Cable Telecommunications Engineers) 35, section 8.1.
pub(crate) const CUE_REGISTRATION: [u8; 4] = *b"CUEI";

/// How the audio of an elementary stream is coded. Why: the receiver picks the decoder by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCoding {
    /// MPEG (Moving Picture Experts Group) audio, layers I to III.
    Mpeg,
    /// AAC (Advanced Audio Coding) with ADTS (Audio Data Transport Stream) headers.
    AacAdts,
    /// AAC in LATM (Low-overhead Audio Transport Multiplex).
    AacLatm,
    /// AC-3 (Audio Codec 3).
    Ac3,
    /// E-AC-3 (Enhanced AC-3).
    EnhancedAc3,
    /// SMPTE (Society of Motion Picture and Television Engineers) ST 302: PCM (Pulse Code Modulation) audio.
    Pcm302m,
}

/// One elementary stream of a programme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementaryStream {
    pub packet_identifier: u16,
    /// The stream_type byte of the PMT.
    pub stream_type: u8,
    /// `None`: not audio that this library knows (video, data).
    pub audio: Option<AudioCoding>,
    /// The ISO (International Organization for Standardization) 639 language code, when the PMT has one.
    pub language: Option<String>,
    /// True: the stream carries splice cues of SCTE (Society of Cable Telecommunications Engineers) 35.
    pub cues: bool,
}

/// One programme of the stream. `streams` is empty until its PMT arrives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub number: u16,
    pub map_packet_identifier: u16,
    /// The packet identifier that carries the PCR (Program Clock Reference).
    pub clock_packet_identifier: Option<u16>,
    /// The PMT has the registration "CUEI": the programme says that it follows SCTE 35. Why: a splicer can refuse
    /// cues without it, so a person must be able to see that it is missing.
    pub cue_registration: bool,
    pub streams: Vec<ElementaryStream>,
}

/// The tables read so far.
#[derive(Default)]
pub(crate) struct Tables {
    assembler: SectionAssembler,
    /// The version of the PAT.
    association_version: Option<u8>,
    /// Section number of the PAT → its (programme number, PMT packet identifier) pairs.
    association: BTreeMap<u8, Vec<(u16, u16)>>,
    /// Programme number → the programme.
    programs: BTreeMap<u16, Program>,
}

impl Tables {
    pub(crate) fn programs(&self) -> Vec<Program> {
        self.programs.values().cloned().collect()
    }

    /// Tells if table sections travel on this packet identifier.
    pub(crate) fn carries(&self, packet_identifier: u16) -> bool {
        packet_identifier == ASSOCIATION_PACKET_IDENTIFIER
            || self.programs.values().any(|program| program.map_packet_identifier == packet_identifier)
    }

    pub(crate) fn is_audio(&self, packet_identifier: u16) -> bool {
        self.programs
            .values()
            .flat_map(|program| &program.streams)
            .any(|stream| stream.packet_identifier == packet_identifier && stream.audio.is_some())
    }

    /// Tells if this packet identifier is H.264 (stream type 0x1b) or H.265 (0x24) video.
    pub(crate) fn is_video(&self, packet_identifier: u16) -> bool {
        self.programs
            .values()
            .flat_map(|program| &program.streams)
            .any(|stream| stream.packet_identifier == packet_identifier && matches!(stream.stream_type, 0x1b | 0x24))
    }

    /// The programmes that name this packet identifier as a stream of splice cues, and the packet identifier of the clock
    /// of the first one.
    pub(crate) fn cue_programs(&self, packet_identifier: u16) -> (Vec<u16>, Option<u16>) {
        let mut programs = self.programs.values().filter(|program| program.streams.iter().any(|stream| stream.cues && stream.packet_identifier == packet_identifier)).peekable();
        let clock_packet_identifier = programs.peek().and_then(|program| program.clock_packet_identifier);
        (programs.map(|program| program.number).collect(), clock_packet_identifier)
    }

    pub(crate) fn is_cues(&self, packet_identifier: u16) -> bool {
        self.programs.values().flat_map(|program| &program.streams).any(|stream| stream.cues && stream.packet_identifier == packet_identifier)
    }

    /// Forgets the part of a section after a lost packet.
    pub(crate) fn discard(&mut self, packet_identifier: u16) {
        self.assembler.discard(packet_identifier);
    }

    /// Reads the payload of one packet. Gives true when a table changed.
    pub(crate) fn read(&mut self, packet_identifier: u16, unit_start: bool, payload: &[u8], counters: &mut Counters) -> bool {
        let mut changed = false;
        for section in self.assembler.read(packet_identifier, unit_start, payload) {
            changed |= self.section(packet_identifier, &section, counters);
        }
        changed
    }

    /// Reads one whole section.
    fn section(&mut self, packet_identifier: u16, section: &[u8], counters: &mut Counters) -> bool {
        if section.len() < 12 {
            return false;
        }
        if checksum(section) != 0 {
            counters.checksum_errors += 1;
            return false;
        }
        if section[5] & 1 == 0 {
            return false; // a table that is not yet in force
        }
        let body = &section[..section.len() - 4];
        match section[0] {
            0x00 if packet_identifier == ASSOCIATION_PACKET_IDENTIFIER => self.association(body),
            0x02 => self.map(packet_identifier, body),
            _ => false,
        }
    }

    /// Reads a PAT section.
    fn association(&mut self, section: &[u8]) -> bool {
        let version = (section[5] >> 1) & 0x1f;
        if self.association_version != Some(version) {
            self.association_version = Some(version);
            self.association.clear();
        }
        let entries = section[8..]
            .chunks_exact(4)
            .map(|entry| (u16::from_be_bytes([entry[0], entry[1]]), u16::from_be_bytes([entry[2] & 0x1f, entry[3]])))
            // Programme number 0 names the network table, not a programme.
            .filter(|(number, _)| *number != 0)
            .collect();
        self.association.insert(section[6], entries);
        let named: BTreeMap<u16, u16> = self.association.values().flatten().copied().collect();
        let wanted: BTreeMap<u16, u16> = named.into_iter().take(MOST_PROGRAMS).collect();
        let before = self.programs.len();
        let mut changed = false;
        self.programs.retain(|number, program| wanted.get(number) == Some(&program.map_packet_identifier));
        changed |= before != self.programs.len();
        for (number, map_packet_identifier) in wanted {
            self.programs.entry(number).or_insert_with(|| {
                changed = true;
                Program { number, map_packet_identifier, clock_packet_identifier: None, cue_registration: false, streams: Vec::new() }
            });
        }
        changed
    }

    /// Reads a PMT section.
    fn map(&mut self, packet_identifier: u16, section: &[u8]) -> bool {
        if section.len() < 12 {
            return false; // too short for the clock and the programme information length
        }
        let number = u16::from_be_bytes([section[3], section[4]]);
        let Some(program) = self.programs.get_mut(&number).filter(|program| program.map_packet_identifier == packet_identifier)
        else {
            return false;
        };
        let clock = u16::from_be_bytes([section[8] & 0x1f, section[9]]);
        let mut streams = Vec::new();
        let mut position = 12 + twelve_bits(section[10], section[11]);
        let program_registration = section.get(12..position).and_then(registration);
        let cue_registration = program_registration == Some(CUE_REGISTRATION);
        while position + 5 <= section.len() && streams.len() < MOST_STREAMS_OF_A_PROGRAM {
            let stream_type = section[position];
            let elementary_packet_identifier = u16::from_be_bytes([section[position + 1] & 0x1f, section[position + 2]]);
            let end = position + 5 + twelve_bits(section[position + 3], section[position + 4]);
            let Some(descriptors) = section.get(position + 5..end) else { break };
            let (audio, language) = describe(stream_type, descriptors);
            let cues = carries_cues(stream_type, program_registration, registration(descriptors));
            streams.push(ElementaryStream { packet_identifier: elementary_packet_identifier, stream_type, audio, language, cues });
            position = end;
        }
        let clock_packet_identifier = Some(clock);
        let changed = program.streams != streams || program.clock_packet_identifier != clock_packet_identifier || program.cue_registration != cue_registration;
        program.streams = streams;
        program.cue_registration = cue_registration;
        program.clock_packet_identifier = clock_packet_identifier;
        changed
    }
}

/// Gives the format identifier of the first registration descriptor (tag 0x05) in a descriptor loop.
fn registration(mut descriptors: &[u8]) -> Option<[u8; 4]> {
    while let [tag, length, rest @ ..] = descriptors {
        let body = rest.get(..*length as usize)?;
        if *tag == 0x05 {
            return body.first_chunk().copied();
        }
        descriptors = &rest[*length as usize..];
    }
    None
}

/// Tells if a stream carries splice cues. SCTE 35 gives them stream type 0x86 and puts the registration "CUEI" in the
/// programme information. A stream of that type is taken when the registration is missing too, but not when a registration
/// says that it is something else: a film for sale (registration "HDMV") has sound of the type 0x86. Some multiplexers send
/// private data (0x06) with the registration on the stream itself.
fn carries_cues(stream_type: u8, program_registration: Option<[u8; 4]>, stream_registration: Option<[u8; 4]>) -> bool {
    match stream_type {
        0x86 => stream_registration.map_or(program_registration != Some(*b"HDMV"), |registration| registration == CUE_REGISTRATION),
        0x06 => stream_registration == Some(CUE_REGISTRATION),
        _ => false,
    }
}

/// Gives the audio coding and the language of a stream from its stream_type and descriptors.
fn describe(stream_type: u8, mut descriptors: &[u8]) -> (Option<AudioCoding>, Option<String>) {
    let mut audio = match stream_type {
        0x03 | 0x04 => Some(AudioCoding::Mpeg),
        0x0f => Some(AudioCoding::AacAdts),
        0x11 => Some(AudioCoding::AacLatm),
        0x81 => Some(AudioCoding::Ac3),
        0x87 => Some(AudioCoding::EnhancedAc3),
        _ => None,
    };
    let mut language = None;
    while let [tag, length, rest @ ..] = descriptors {
        let Some(body) = rest.get(..*length as usize) else { break };
        // Stream type 6 is private data: a descriptor says what it really is.
        let private = stream_type == 0x06;
        match *tag {
            0x0a if body.len() >= 3 && body[..3].iter().all(u8::is_ascii_alphabetic) => {
                language = Some(String::from_utf8_lossy(&body[..3]).into_owned());
            }
            0x05 if private && body.starts_with(b"BSSD") => audio = Some(AudioCoding::Pcm302m),
            0x05 if private && body.starts_with(b"AC-3") => audio = Some(AudioCoding::Ac3),
            0x05 if private && body.starts_with(b"EAC3") => audio = Some(AudioCoding::EnhancedAc3),
            0x6a if private => audio = Some(AudioCoding::Ac3),
            0x7a if private => audio = Some(AudioCoding::EnhancedAc3),
            _ => {}
        }
        descriptors = &rest[*length as usize..];
    }
    (audio, language)
}

/// The CRC of MPEG-2 sections. Over a whole good section, with its own CRC, it gives 0.
pub(crate) fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0xffff_ffff, |mut remainder, byte| {
        remainder ^= (*byte as u32) << 24;
        for _ in 0..8 {
            remainder = if remainder & 0x8000_0000 != 0 { (remainder << 1) ^ 0x04c1_1db7 } else { remainder << 1 };
        }
        remainder
    })
}
