// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The `chna` (channel allocation) chunk: which track of the file is which track of the Audio Definition Model.
//!
//! The layout is that of ITU-R BS.2088-2 section 8: two 16-bit numbers (tracks used, identifiers used), then structures of
//! 40 bytes. Each has the track (16 bits, from 1), the identifier of the track (12 characters), its format (14), its
//! pack (11) and one byte of padding. All numbers are little-endian. A structure whose track is 0 is not used.

use crate::identifier::{Identifier, IdentifierKind};
use std::collections::BTreeSet;

/// The size of the two numbers at the start, and of one structure.
const START_SIZE: usize = 4;
const ENTRY_SIZE: usize = 40;

/// One used structure: a track of the file for some of its time.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackEntry {
    /// The track in the file, from 1.
    pub track: u16,
    pub identifier: Identifier,
    /// Its channel format, or its track format in older files.
    pub format: Identifier,
    /// None: the format names a pack by itself (section 8.2).
    pub pack: Option<Identifier>,
}

/// The content of the chunk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChannelAllocation {
    pub entries: Vec<TrackEntry>,
    /// The structures after them that are not used. They are written again, so that the chunk keeps its size.
    pub unused_entries: usize,
}

/// Reads characters that zero bytes fill to the end.
fn text_of(bytes: &[u8]) -> Result<&str, String> {
    let end = bytes.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
    std::str::from_utf8(&bytes[..end]).map_err(|_| "characters that are not text".to_string())
}

fn number_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

impl TrackEntry {
    /// Reads one structure of 40 bytes. None: it is not used.
    fn read(bytes: &[u8]) -> Result<Option<TrackEntry>, String> {
        let track = number_at(bytes, 0);
        if track == 0 {
            return Ok(None);
        }
        let format = text_of(&bytes[14..28])?;
        // Section 8.2: a channel format has "_00" behind it, to fill the field.
        let format = if format.starts_with("AC_") { format.strip_suffix("_00").unwrap_or(format) } else { format };
        let format = Identifier::read(format)?;
        if !matches!(format.kind(), IdentifierKind::ChannelFormat | IdentifierKind::TrackFormat) {
            return Err(format!("{format} is not the format of a track"));
        }
        let pack = Some(text_of(&bytes[28..39])?).filter(|text| !text.is_empty());
        Ok(Some(TrackEntry {
            track,
            identifier: Identifier::read_kind(text_of(&bytes[2..14])?, IdentifierKind::TrackUnique)?,
            format,
            pack: pack.map(|text| Identifier::read_kind(text, IdentifierKind::PackFormat)).transpose()?,
        }))
    }

    fn write(&self, bytes: &mut Vec<u8>) {
        let end = bytes.len() + ENTRY_SIZE;
        bytes.extend(self.track.to_le_bytes());
        bytes.extend(self.identifier.to_string().bytes());
        bytes.extend(self.format.to_string().bytes());
        if self.format.kind() == IdentifierKind::ChannelFormat {
            bytes.extend(b"_00");
        }
        bytes.extend(self.pack.iter().flat_map(|pack| pack.to_string().into_bytes()));
        bytes.resize(end, 0);
    }
}

impl ChannelAllocation {
    /// Reads the content of a chunk. Used structures behind unused ones are taken too, and then stand before them.
    pub fn read(bytes: &[u8]) -> Result<ChannelAllocation, String> {
        if bytes.len() < START_SIZE || !(bytes.len() - START_SIZE).is_multiple_of(ENTRY_SIZE) {
            return Err(format!("{} bytes, where {START_SIZE} and a number of times {ENTRY_SIZE} are expected", bytes.len()));
        }
        let declared = usize::from(number_at(bytes, 2));
        let mut allocation = ChannelAllocation::default();
        for (number, entry) in bytes[START_SIZE..].chunks_exact(ENTRY_SIZE).enumerate() {
            match TrackEntry::read(entry).map_err(|error| format!("structure {}: {error}", number + 1))? {
                Some(entry) => allocation.entries.push(entry),
                None => allocation.unused_entries += 1,
            }
        }
        if allocation.entries.len() != declared {
            return Err(format!("{} structures are used, where the chunk says {declared}", allocation.entries.len()));
        }
        Ok(allocation)
    }

    /// Writes the content of the chunk.
    pub fn write(&self) -> Result<Vec<u8>, String> {
        let entry_count = u16::try_from(self.entries.len()).map_err(|_| "more than 65535 tracks".to_string())?;
        let mut bytes = Vec::with_capacity(START_SIZE + (self.entries.len() + self.unused_entries) * ENTRY_SIZE);
        // There are no more tracks than entries, so this fits too.
        bytes.extend((self.tracks().len() as u16).to_le_bytes());
        bytes.extend(entry_count.to_le_bytes());
        self.entries.iter().for_each(|entry| entry.write(&mut bytes));
        bytes.resize(bytes.len() + self.unused_entries * ENTRY_SIZE, 0);
        Ok(bytes)
    }

    /// Gives the tracks of the file that are used, each one time.
    pub fn tracks(&self) -> BTreeSet<u16> {
        self.entries.iter().map(|entry| entry.track).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(track: u16, number: u32, format: &str, pack: Option<&str>) -> TrackEntry {
        TrackEntry { track, identifier: Identifier::track_unique(number), format: Identifier::read(format).unwrap(), pack: pack.map(|text| Identifier::read(text).unwrap()) }
    }

    /// The example of section 8.3.1, byte for byte.
    #[test]
    fn the_stereo_example_of_the_recommendation() {
        let allocation = ChannelAllocation { entries: vec![entry(1, 1, "AC_00010001", Some("AP_00010002")), entry(2, 2, "AT_00010002_01", Some("AP_00010002"))], unused_entries: 0 };
        let bytes = allocation.write().unwrap();
        assert_eq!(bytes, b"\x02\0\x02\0\x01\0ATU_00000001AC_00010001_00AP_00010002\0\x02\0ATU_00000002AT_00010002_01AP_00010002\0");
        assert_eq!(bytes.len(), 84);
        assert_eq!(ChannelAllocation::read(&bytes), Ok(allocation));
    }

    /// Section 8.3.2: tracks that are shared by objects at different times, and unused structures.
    #[test]
    fn the_object_example_of_the_recommendation() {
        let entries = vec![entry(1, 1, "AT_00031001_01", Some("AP_00031001")), entry(1, 2, "AT_00031003_01", Some("AP_00031002")), entry(1, 3, "AT_00031004_01", None), entry(2, 4, "AT_00031002_01", Some("AP_00031001"))];
        let allocation = ChannelAllocation { entries, unused_entries: 28 };
        let bytes = allocation.write().unwrap();
        assert_eq!((bytes.len(), &bytes[..4]), (1284, &[2, 0, 4, 0][..]));
        assert_eq!(ChannelAllocation::read(&bytes), Ok(allocation));
    }

    #[test]
    fn damaged_chunks_are_refused_at_every_length() {
        let bytes = ChannelAllocation { entries: vec![entry(1, 1, "AC_00010003", Some("AP_00010001"))], unused_entries: 1 }.write().unwrap();
        for length in 0..bytes.len() {
            // Without its unused structure the chunk is whole again.
            assert_eq!(ChannelAllocation::read(&bytes[..length]).is_ok(), length == 44, "{length}");
        }
        for (at, byte) in [(2, 2), (6, b'X'), (17, 0xFF), (18, b'O'), (33, b'Z')] {
            let mut damaged = bytes.clone();
            damaged[at] = byte;
            assert!(ChannelAllocation::read(&damaged).is_err(), "byte {at}");
        }
    }
}
