// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice_info_section of SCTE (Society of Cable Telecommunications Engineers) 35: the table that carries one command and its descriptors.
//!
//! ```text
//! table_id 0xFC (8)  section_syntax_indicator 0 (1)  private_indicator (1)  sap_type (2)  section_length (12)
//! protocol_version 0 (8)  encrypted_packet (1)  encryption_algorithm (6)  pts_adjustment (33)  cw_index (8)  tier (12)
//! splice_command_length (12)  splice_command_type (8)  command  descriptor_loop_length (16)  descriptors
//! alignment_stuffing  E_CRC_32 (32, only when encrypted)  CRC_32 (32)
//! ```
//!
//! From the command type to E_CRC_32 the bytes can be encrypted. CRC means Cyclic Redundancy Check.

use crate::bits::{Reader, Writer};
use crate::{add_ticks, DecodeError, EncodeError, SpliceCommand, SpliceDescriptor, SplicePoint};

/// The table_id of a splice_info_section.
pub const TABLE_IDENTIFIER: u8 = 0xFC;
/// The splice_command_length of a sender that does not tell it (allowed for old equipment).
const NO_COMMAND_LENGTH: u16 = 0xFFF;
/// The bytes before the section_length counts.
const HEADER_LENGTH: usize = 3;
const CHECKSUM_LENGTH: usize = 4;
/// The largest section_length (SCTE 35, section_length).
const MAXIMUM_SECTION_LENGTH: usize = 4093;

/// One splice_info_section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpliceInformationSection {
    /// The private_indicator. The standard says 0.
    pub private_indicator: bool,
    /// The kind of SAP (Stream Access Point) at the splice: 0 to 2, or 3 for not told.
    pub stream_access_point_type: u8,
    /// The encryption algorithm, 6 bits. It has no meaning when the body is clear, and is kept as sent.
    pub encryption_algorithm: u8,
    /// The pts_adjustment: added to every time of the command, with the wrap at 33 bits. A device that gives the stream new times changes
    /// this, not the command: see [`add_to_time_adjustment`].
    pub time_adjustment: u64,
    /// The number of the key of an encrypted body. It has no meaning when the body is clear, and is kept as sent.
    pub control_word_index: u8,
    /// The authorisation tier, 12 bits. 0xFFF: all.
    pub tier: u16,
    pub body: SectionBody,
}

/// The part of a section that can be encrypted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionBody {
    Clear(ClearBody),
    /// Encrypted: the command and its descriptors cannot be read here.
    Encrypted {
        /// The splice_command_length, which is not encrypted.
        command_length: u16,
        /// From the command type to E_CRC_32, as sent.
        bytes: Vec<u8>,
    },
}

/// The command and the descriptors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClearBody {
    pub command: SpliceCommand,
    /// False: the sender wrote 0xFFF in place of the command length. Kept so that the section is written as it was read.
    pub has_command_length: bool,
    pub descriptors: Vec<SpliceDescriptor>,
    /// Bytes after the descriptors, with no meaning.
    pub alignment_stuffing: Vec<u8>,
}

impl SpliceInformationSection {
    /// Makes a clear section for all tiers, with no time adjustment.
    pub fn new(command: SpliceCommand, descriptors: Vec<SpliceDescriptor>) -> Self {
        SpliceInformationSection {
            private_indicator: false,
            stream_access_point_type: 3,
            encryption_algorithm: 0,
            time_adjustment: 0,
            control_word_index: 0,
            tier: 0xFFF,
            body: SectionBody::Clear(ClearBody { command, has_command_length: true, descriptors, alignment_stuffing: Vec::new() }),
        }
    }

    /// Reads one section, from its table_id to its CRC_32. The slice must hold the section and nothing more.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let contents = contents(bytes)?;
        check(bytes)?;
        Self::read(contents)
    }

    /// Reads one section and does not check its CRC_32. Why: a monitor can show what a damaged cue seems to say. Do not
    /// splice on it.
    pub fn decode_ignoring_checksum(bytes: &[u8]) -> Result<Self, DecodeError> {
        Self::read(contents(bytes)?)
    }

    /// Reads the section without its CRC_32.
    fn read(contents: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(contents);
        reader.bits("table_id", 9)?; // and the section_syntax_indicator: contents() judged both
        let private_indicator = reader.flag("private_indicator")?;
        let stream_access_point_type = reader.bits("sap_type", 2)? as u8;
        reader.bits("section_length", 12)?;
        let protocol_version = reader.byte("protocol_version")?;
        if protocol_version != 0 {
            return Err(DecodeError::ProtocolVersion(protocol_version));
        }
        let encrypted = reader.flag("encrypted_packet")?;
        Ok(SpliceInformationSection {
            private_indicator,
            stream_access_point_type,
            encryption_algorithm: reader.bits("encryption_algorithm", 6)? as u8,
            time_adjustment: reader.bits("pts_adjustment", 33)?,
            control_word_index: reader.byte("cw_index")?,
            tier: reader.bits("tier", 12)? as u16,
            body: SectionBody::read(&mut reader, encrypted)?,
        })
    }

    /// Writes the section, with its lengths and its CRC_32. Reserved bits are ones.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        let (command_length, body) = self.body.to_bytes()?;
        let mut rest = Writer::default();
        rest.bits("protocol_version", 0, 8)?;
        rest.flag(matches!(self.body, SectionBody::Encrypted { .. }))?;
        rest.bits("encryption_algorithm", self.encryption_algorithm.into(), 6)?;
        rest.bits("pts_adjustment", self.time_adjustment, 33)?;
        rest.bits("cw_index", self.control_word_index.into(), 8)?;
        rest.bits("tier", self.tier.into(), 12)?;
        rest.bits("splice_command_length", command_length.into(), 12)?;
        rest.bytes(&body);
        let rest = rest.finish();

        let section_length = rest.len() + CHECKSUM_LENGTH;
        if section_length > MAXIMUM_SECTION_LENGTH {
            return Err(EncodeError::OutOfRange { field: "section_length", value: section_length as u64, maximum: MAXIMUM_SECTION_LENGTH as u64 });
        }
        let mut section = Writer::default();
        section.bits("table_id", TABLE_IDENTIFIER.into(), 8)?;
        section.flag(false)?; // section_syntax_indicator
        section.flag(self.private_indicator)?;
        section.bits("sap_type", self.stream_access_point_type.into(), 2)?;
        section.bits("section_length", section_length as u64, 12)?;
        section.bytes(&rest);
        Ok(with_checksum(section.finish()))
    }

    /// Gives the command and the descriptors, or `None` when the section is encrypted.
    pub fn clear_body(&self) -> Option<&ClearBody> {
        match &self.body {
            SectionBody::Clear(body) => Some(body),
            SectionBody::Encrypted { .. } => None,
        }
    }

    /// Gives the time in the present time base for a time in the command: the pts_adjustment is added, with the wrap.
    pub fn effective_time(&self, presentation_time: u64) -> u64 {
        add_ticks(presentation_time, self.time_adjustment)
    }

    /// Gives the effective time of the splice. `None`: encrypted, immediate, or a command with no time. For a splice of
    /// components it is the time of the first one.
    pub fn splice_time(&self) -> Option<u64> {
        let presentation_time = match &self.clear_body()?.command {
            SpliceCommand::TimeSignal { presentation_time } => *presentation_time,
            SpliceCommand::SpliceInsert(insert) => match &insert.details.as_ref()?.point {
                SplicePoint::Program { presentation_time } => *presentation_time,
                SplicePoint::Components(components) => components.first()?.presentation_time,
                SplicePoint::ProgramImmediate | SplicePoint::ComponentsImmediate(_) => None,
            },
            _ => None,
        };
        presentation_time.map(|presentation_time| self.effective_time(presentation_time))
    }
}

impl SectionBody {
    /// Reads from the splice_command_length to the end.
    fn read(reader: &mut Reader, encrypted: bool) -> Result<Self, DecodeError> {
        let command_length = reader.bits("splice_command_length", 12)? as u16;
        if encrypted {
            let bytes = reader.rest();
            // the least there can be: a command type, an empty descriptor loop and E_CRC_32
            if bytes.len() < 1 + 2 + CHECKSUM_LENGTH {
                return Err(DecodeError::Truncated("the encrypted part"));
            }
            return Ok(SectionBody::Encrypted { command_length, bytes: bytes.to_vec() });
        }
        let command_type = reader.byte("splice_command_type")?;
        let has_command_length = command_length != NO_COMMAND_LENGTH;
        let command = SpliceCommand::read(command_type, has_command_length.then_some(command_length.into()), reader)?;
        let loop_length = reader.word("descriptor_loop_length")?;
        let descriptors = SpliceDescriptor::read_all(reader.take("the descriptor loop", loop_length.into())?)?;
        Ok(SectionBody::Clear(ClearBody { command, has_command_length, descriptors, alignment_stuffing: reader.rest().to_vec() }))
    }

    /// Gives the splice_command_length, and the bytes from the command type on.
    fn to_bytes(&self) -> Result<(u16, Vec<u8>), EncodeError> {
        let body = match self {
            SectionBody::Encrypted { command_length, bytes } => return Ok((*command_length, bytes.clone())),
            SectionBody::Clear(body) => body,
        };
        let command = body.command.to_bytes()?;
        let command_length = body.command_length(command.len())?;
        let mut descriptor_loop = Vec::new();
        for descriptor in &body.descriptors {
            descriptor.write(&mut descriptor_loop)?;
        }
        let mut writer = Writer::default();
        writer.bits("splice_command_type", body.command.command_type().into(), 8)?;
        writer.bytes(&command);
        writer.counted("descriptor_loop_length", 16, &descriptor_loop)?;
        writer.bytes(&body.alignment_stuffing);
        Ok((command_length, writer.finish()))
    }
}

impl ClearBody {
    /// Gives the splice_command_length to write for a command of `length` bytes.
    fn command_length(&self, length: usize) -> Result<u16, EncodeError> {
        if !self.has_command_length {
            return match &self.command {
                SpliceCommand::Other { command_type, .. } => Err(EncodeError::UnknownCommandLength(*command_type)),
                _ => Ok(NO_COMMAND_LENGTH),
            };
        }
        u16::try_from(length).ok().filter(|length| *length < NO_COMMAND_LENGTH).ok_or(EncodeError::OutOfRange {
            field: "splice_command_length",
            value: length as u64,
            maximum: u64::from(NO_COMMAND_LENGTH) - 1,
        })
    }
}

/// Checks the table_id and the length, and gives the section without its CRC_32.
fn contents(bytes: &[u8]) -> Result<&[u8], DecodeError> {
    let mut reader = Reader::new(bytes);
    let table_identifier = reader.byte("table_id")?;
    if table_identifier != TABLE_IDENTIFIER {
        return Err(DecodeError::TableIdentifier(table_identifier));
    }
    if reader.flag("section_syntax_indicator")? {
        return Err(DecodeError::LongSection);
    }
    reader.bits("sap_type", 3)?;
    let length = HEADER_LENGTH + reader.bits("section_length", 12)? as usize;
    if bytes.len() < length {
        return Err(DecodeError::Truncated("the section"));
    }
    if bytes.len() > length {
        return Err(DecodeError::TrailingBytes(bytes.len() - length));
    }
    let end = length.checked_sub(CHECKSUM_LENGTH).filter(|end| *end >= HEADER_LENGTH).ok_or(DecodeError::Truncated("CRC_32"))?;
    Ok(&bytes[..end])
}

/// Checks the CRC_32 at the end of the bytes.
fn check(bytes: &[u8]) -> Result<(), DecodeError> {
    let (contents, received) = bytes.split_last_chunk::<CHECKSUM_LENGTH>().ok_or(DecodeError::Truncated("CRC_32"))?;
    let (computed, received) = (checksum(contents), u32::from_be_bytes(*received));
    if computed == received {
        Ok(())
    } else {
        Err(DecodeError::Checksum { computed, received })
    }
}

fn with_checksum(mut bytes: Vec<u8>) -> Vec<u8> {
    let checksum = checksum(&bytes);
    bytes.extend_from_slice(&checksum.to_be_bytes());
    bytes
}

/// Adds an offset to the pts_adjustment of a section, with the wrap at 33 bits, and writes its new CRC_32. To take an
/// offset away, add 2^33 less the offset.
///
/// Why: a device that gives a stream new times must do this to each cue that it passes on. All other bytes stay as they
/// were, so it is right for encrypted sections and for commands and descriptors that this crate cannot read.
pub fn add_to_time_adjustment(section: &[u8], offset: u64) -> Result<Vec<u8>, DecodeError> {
    let mut reader = Reader::new(contents(section)?);
    check(section)?;
    reader.take("section_length", HEADER_LENGTH)?;
    let protocol_version = reader.byte("protocol_version")?;
    if protocol_version != 0 {
        return Err(DecodeError::ProtocolVersion(protocol_version));
    }
    reader.bits("encryption_algorithm", 7)?;
    let adjustment = add_ticks(reader.bits("pts_adjustment", 33)?, offset);
    let mut bytes = section[..section.len() - CHECKSUM_LENGTH].to_vec();
    // The field is the last bit of byte 4 and the four bytes after it.
    bytes[4] = bytes[4] & 0xFE | (adjustment >> 32) as u8;
    bytes[5..9].copy_from_slice(&(adjustment as u32).to_be_bytes());
    Ok(with_checksum(bytes))
}

/// The CRC of MPEG-2 (Moving Picture Experts Group) sections. Over a whole good section, with its own CRC, it gives 0.
pub fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0xFFFF_FFFF, |mut remainder, byte| {
        remainder ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            remainder = if remainder & 0x8000_0000 != 0 { (remainder << 1) ^ 0x04C1_1DB7 } else { remainder << 1 };
        }
        remainder
    })
}
