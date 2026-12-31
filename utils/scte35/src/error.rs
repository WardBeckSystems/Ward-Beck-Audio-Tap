// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Why a section of SCTE (Society of Cable Telecommunications Engineers) 35 could not be read or written. The text goes to a log.

use std::fmt;

/// Why a section could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The bytes end inside this field.
    Truncated(&'static str),
    /// More bytes follow the end of the section: how many.
    TrailingBytes(usize),
    /// The first byte is not 0xFC: this is a different table.
    TableIdentifier(u8),
    /// The section_syntax_indicator is set: a long section, which SCTE 35 does not have.
    LongSection,
    /// A protocol_version that is not 0 has a different structure.
    ProtocolVersion(u8),
    /// The CRC (Cyclic Redundancy Check) does not agree: the section is damaged.
    Checksum { computed: u32, received: u32 },
    /// The command does not fill the length that the section gives for it.
    CommandLength { command_type: u8, length: usize, read: usize },
    /// The section gives no command length (0xFFF), and this command's end cannot be found without it.
    UnknownCommandLength(u8),
    /// The descriptor does not fill its own length.
    DescriptorLength { tag: u8, length: usize, read: usize },
    /// Component mode with no component.
    NoComponents,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Truncated(field) => write!(formatter, "the bytes end inside {field}"),
            DecodeError::TrailingBytes(count) => write!(formatter, "{count} bytes follow the end of the section"),
            DecodeError::TableIdentifier(identifier) => write!(formatter, "table identifier {identifier:#04X}, not 0xFC"),
            DecodeError::LongSection => write!(formatter, "the section_syntax_indicator is set: not an SCTE 35 section"),
            DecodeError::ProtocolVersion(version) => write!(formatter, "protocol version {version}: only 0 is known"),
            DecodeError::Checksum { computed, received } => {
                write!(formatter, "the checksum is {received:#010X}, but the bytes give {computed:#010X}")
            }
            DecodeError::CommandLength { command_type, length, read } => {
                write!(formatter, "command {command_type:#04X} has {length} bytes, but its fields fill {read}")
            }
            DecodeError::UnknownCommandLength(command_type) => {
                write!(formatter, "command {command_type:#04X} is not known and the section does not give its length")
            }
            DecodeError::DescriptorLength { tag, length, read } => {
                write!(formatter, "descriptor {tag:#04X} has {length} bytes, but its fields fill {read}")
            }
            DecodeError::NoComponents => write!(formatter, "component mode with no component"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Why a section could not be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// The value, or the length, does not fit this field.
    OutOfRange { field: &'static str, value: u64, maximum: u64 },
    /// Component mode with no component.
    NoComponents,
    /// The bytes of an unknown command or descriptor are given for a type that this crate knows.
    KnownType(u8),
    /// An unknown command must give its length, or no receiver finds its end.
    UnknownCommandLength(u8),
    /// The list of segmentation identifiers (type 0x0D) cannot be read.
    IdentifierList,
    /// Bytes after the sub-segment fields need these fields before them.
    AdditionalBytes,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::OutOfRange { field, value, maximum } => write!(formatter, "{field} is {value}: the maximum is {maximum}"),
            EncodeError::NoComponents => write!(formatter, "component mode with no component"),
            EncodeError::KnownType(number) => write!(formatter, "type {number:#04X} is known: give its fields, not its bytes"),
            EncodeError::UnknownCommandLength(command_type) => write!(formatter, "command {command_type:#04X} is not known, so its length must be written"),
            EncodeError::IdentifierList => write!(formatter, "the list of segmentation identifiers cannot be read"),
            EncodeError::AdditionalBytes => write!(formatter, "additional bytes of a segmentation descriptor need the sub-segment fields"),
        }
    }
}

impl std::error::Error for EncodeError {}
