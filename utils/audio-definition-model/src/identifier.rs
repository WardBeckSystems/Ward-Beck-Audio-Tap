// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The identifiers of the elements, as ITU-R BS.2076-3 section 6 (table A1-62) lays them out.

use std::fmt;

/// The kind of element that an identifier names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdentifierKind {
    Programme,
    Content,
    Object,
    AlternativeValueSet,
    PackFormat,
    ChannelFormat,
    BlockFormat,
    StreamFormat,
    TrackFormat,
    TrackUnique,
}

/// Each kind with its first letters and the number of hexadecimal digits in each of its groups. Longer first letters
/// stand before the ones that they start with.
const LAYOUTS: [(IdentifierKind, &str, &[usize]); 10] = [
    (IdentifierKind::Programme, "APR_", &[4]),
    (IdentifierKind::Content, "ACO_", &[4]),
    (IdentifierKind::AlternativeValueSet, "AVS_", &[4, 4]),
    (IdentifierKind::TrackUnique, "ATU_", &[8]),
    (IdentifierKind::Object, "AO_", &[4]),
    (IdentifierKind::PackFormat, "AP_", &[8]),
    (IdentifierKind::ChannelFormat, "AC_", &[8]),
    (IdentifierKind::BlockFormat, "AB_", &[8, 8]),
    (IdentifierKind::StreamFormat, "AS_", &[8]),
    (IdentifierKind::TrackFormat, "AT_", &[8, 2]),
];

/// The first number that a file may give to an element of its own. Smaller ones are common definitions (ITU-R BS.2094).
pub const FIRST_OWN_NUMBER: u16 = 0x1000;

/// An identifier. Two that differ only in the case of their digits are the same one (section 6), so the digits are kept
/// in small letters, as ITU-R BS.2094 writes them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Identifier {
    kind: IdentifierKind,
    digits: String,
}

impl Identifier {
    /// Reads an identifier of any kind.
    pub fn read(text: &str) -> Result<Identifier, String> {
        let wrong = || format!("\"{text}\" is not an identifier of ITU-R BS.2076");
        let (kind, letters, groups) = LAYOUTS.iter().find(|(_, letters, _)| text.starts_with(letters)).ok_or_else(wrong)?;
        let digits = &text[letters.len()..];
        let parts: Vec<&str> = digits.split('_').collect();
        let right = parts.len() == groups.len() && parts.iter().zip(*groups).all(|(part, length)| part.len() == *length && part.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if right { Ok(Identifier { kind: *kind, digits: digits.to_ascii_lowercase() }) } else { Err(wrong()) }
    }

    /// Reads an identifier that must be of `kind`.
    pub fn read_kind(text: &str, kind: IdentifierKind) -> Result<Identifier, String> {
        Identifier::read(text).and_then(|identifier| if identifier.kind == kind { Ok(identifier) } else { Err(format!("\"{text}\" does not name a {kind:?}")) })
    }

    /// Makes the identifier of a programme, a content or an object.
    pub fn numbered(kind: IdentifierKind, number: u16) -> Identifier {
        Identifier { kind, digits: format!("{number:04x}") }
    }

    /// Makes the identifier of a pack, a channel or a stream: the type of audio and a number.
    pub fn typed(kind: IdentifierKind, type_label: u16, number: u16) -> Identifier {
        Identifier { kind, digits: format!("{type_label:04x}{number:04x}") }
    }

    /// Makes the identifier of block `block` (from 1) of a channel.
    pub fn block(type_label: u16, number: u16, block: u32) -> Identifier {
        Identifier { kind: IdentifierKind::BlockFormat, digits: format!("{type_label:04x}{number:04x}_{block:08x}") }
    }

    /// Makes the identifier of the PCM (Pulse-Code Modulation) stream of channel format `channel`, or of its one track. They
    /// have the same digits (section 6).
    pub fn linear(kind: IdentifierKind, channel: &Identifier) -> Identifier {
        let end = if kind == IdentifierKind::TrackFormat { "_01" } else { "" };
        Identifier { kind, digits: format!("{}{end}", channel.format_digits()) }
    }

    /// Makes the identifier of a track of the file.
    pub fn track_unique(number: u32) -> Identifier {
        Identifier { kind: IdentifierKind::TrackUnique, digits: format!("{number:08x}") }
    }

    pub fn kind(&self) -> IdentifierKind {
        self.kind
    }

    fn number_at(&self, start: usize) -> u16 {
        self.digits.get(start..start + 4).and_then(|digits| u16::from_str_radix(digits, 16).ok()).unwrap_or(0)
    }

    /// Gives the type of audio (table A1-63) of a format element: 1 for loudspeakers, 3 for objects. None: this kind has
    /// no type.
    pub fn type_label(&self) -> Option<u16> {
        use IdentifierKind::*;
        matches!(self.kind, PackFormat | ChannelFormat | BlockFormat | StreamFormat | TrackFormat).then(|| self.number_at(0))
    }

    /// Tells whether this names a common definition of ITU-R BS.2094, which the file does not have to hold.
    pub fn is_common_definition(&self) -> bool {
        self.type_label().is_some() && (1..FIRST_OWN_NUMBER).contains(&self.number_at(4))
    }

    /// Tells whether all the digits are zero. Section 6: such an identifier has no definition. For a track of the file it is
    /// silence.
    pub fn is_zero(&self) -> bool {
        self.digits.bytes().all(|byte| matches!(byte, b'0' | b'_'))
    }

    /// Gives the first eight digits of a format: a channel, its stream and its track have the same ones.
    pub fn format_digits(&self) -> &str {
        self.digits.get(..8).unwrap_or(&self.digits)
    }
}

impl fmt::Display for Identifier {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let letters = LAYOUTS.iter().find(|(kind, ..)| *kind == self.kind).map_or("", |(_, letters, _)| letters);
        write!(formatter, "{letters}{}", self.digits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_read_and_written() {
        for text in ["APR_1001", "ACO_1001", "AO_1001", "AVS_1001_0001", "AP_00010002", "AC_0001000a", "AB_00031001_00000001", "AS_00010001", "AT_00010001_01", "ATU_00000001"] {
            assert_eq!(Identifier::read(text).unwrap().to_string(), text);
        }
        assert_eq!(Identifier::read("AC_0001000A"), Identifier::read("AC_0001000a"));
        for text in ["", "AO_", "AO_10011", "AO_100g", "AP_000010002", "AT_00010001", "AT_00010001_0", "XX_1001", "AO_1001 ", "AO_\u{e9}\u{e9}"] {
            assert!(Identifier::read(text).is_err(), "{text}");
        }
        assert!(Identifier::read_kind("AO_1001", IdentifierKind::Content).is_err());
    }

    #[test]
    fn common_definitions_and_silence_are_known() {
        let is_common = |text: &str| Identifier::read(text).unwrap().is_common_definition();
        assert!(is_common("AP_00010003") && is_common("AT_00010001_01") && !is_common("AP_00031001") && !is_common("AO_0001") && !is_common("AT_00000000_00"));
        assert!(Identifier::track_unique(0).is_zero());
        assert_eq!(Identifier::typed(IdentifierKind::PackFormat, 3, 0x1001).type_label(), Some(3));
    }
}
