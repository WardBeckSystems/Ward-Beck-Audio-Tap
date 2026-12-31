// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The chunks before the audio of a delivered file: bext, the format, iXML, and the ADM (Audio Definition Model) when there is one.
//!
//! - bext is version 2 of EBU (European Broadcasting Union) Tech 3285, which has room for the loudness.
//! - iXML has the elements of the SPROCKETS recorder (M411, broadcast_wave.rs) that say what the file is: its UUID (Universally
//!   Unique Identifier), its one source, its tracks, and the checksum of its audio. Why they are written here again: a library
//!   may not depend on a plugin crate (host/tests/modular.rs).
//! - docs/METADATA-IN-FILES.md has the rules for metadata in files, and a table of what each export carries.
//! - The loudness and the checksum are known only when the audio is written and measured. Their room is filled then.

use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use wbs_audio_definition_model::{lay_out, ChannelAllocation, ChunkName, Document};
use wbs_audio_profile::{Layout, Profile};

/// The program that is named in the files.
const PROGRAM: &str = "Ward-Beck Audio Tap";
/// The bytes of the bext chunk before its coding history, and where the version and the loudness are.
const BEXT_SIZE: usize = 602;
const VERSION_AT: usize = 346;
const LOUDNESS_AT: usize = 412;
/// The number that says: this loudness value is not used (section 2.4).
const NOT_USED: i16 = 0x7FFF;
/// The loudness readings in the order of the fields.
const LOUDNESS_FIELDS: [&str; 5] = ["integrated_loudness", "loudness_range", "true_peak", "maximum_momentary", "maximum_short_term"];
pub(crate) const CHECKSUM_LENGTH: usize = 64;
/// The subformat of PCM (Pulse-Code Modulation) in the extended form of the format chunk.
const LINEAR_SUBFORMAT: [u8; 16] = [1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];
/// The names of the loudspeakers, by their bit in a WAVE file. Names 4 and 5 are those beside a side pair.
const SPEAKERS: [&str; 11] = ["L", "R", "C", "LFE", "LB", "RB", "LC", "RC", "CS", "LS", "RS"];
const SIDE_PAIR: u32 = 0x600;

/// What the headers of one file say.
pub(crate) struct Told<'told> {
    pub identifier: Uuid,
    pub title: &'told str,
    pub role: &'told str,
    pub layout: Layout,
    pub sample_rate: u32,
    pub sample_count: u64,
    /// Samples since midnight. None: nobody declared it.
    pub timecode: Option<u64>,
    /// The recording that the file is made from, when it is only one.
    pub source: Option<Uuid>,
    pub model: Option<&'told (Document, ChannelAllocation)>,
}

/// The bytes before the audio, and the places in them that are filled later.
pub(crate) struct Header {
    pub bytes: Vec<u8>,
    pub loudness_at: u64,
    pub checksum_at: u64,
    /// The file ends with an empty byte after the audio.
    pub is_padded: bool,
}

/// Gives the names of the channels of a layout.
pub(crate) fn channel_names(layout: Layout) -> Vec<String> {
    match layout {
        Layout::Separate => Vec::new(),
        Layout::Mono => vec!["M".into()],
        Layout::Stereo => vec!["L".into(), "R".into()],
        Layout::Speakers(mask) => (0..u32::BITS as usize).filter(|bit| mask >> bit & 1 == 1).map(|bit| speaker_name(bit, mask)).collect(),
    }
}

/// Gives the name of one loudspeaker. The back pair of a layout with no side pair is its surround, as in 5.1.
fn speaker_name(bit: usize, mask: u32) -> String {
    match bit {
        4 if mask & SIDE_PAIR == 0 => "LS".into(),
        5 if mask & SIDE_PAIR == 0 => "RS".into(),
        _ => SPEAKERS.get(bit).map_or_else(|| format!("loudspeaker bit {bit}"), |name| name.to_string()),
    }
}

/// Gives the date and the time of `time` as UTC (Coordinated Universal Time): `2026-12-31` and `23:59:59`.
pub(crate) fn date_and_time(time: SystemTime) -> (String, String) {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    // Days since 1 March of the year 0, so that the day that comes and goes is the last one of a year.
    let days = seconds / 86_400 + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    (format!("{year:04}-{month:02}-{day:02}"), format!("{:02}:{:02}:{:02}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60))
}

/// Writes text so that it can stand in XML (Extensible Markup Language).
fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Told<'_> {
    fn broadcast_extension(&self) -> Vec<u8> {
        let mut bytes = vec![0u8; BEXT_SIZE];
        let mut put = |at: usize, length: usize, text: &str| {
            // The fields are ASCII (American Standard Code for Information Interchange). The whole title is in iXML.
            let letters = text.chars().map(|letter| if letter.is_ascii() { letter as u8 } else { b'_' });
            bytes[at..at + length].iter_mut().zip(letters).for_each(|(byte, letter)| *byte = letter);
        };
        let (date, time) = date_and_time(SystemTime::now());
        put(0, 256, &format!("{}: {}", self.title, self.role));
        put(256, 32, PROGRAM);
        put(288, 32, &self.identifier.simple().to_string());
        put(320, 10, &date);
        put(330, 8, &time);
        // The field has no way to say "not known". Zero is midnight, as other programs write it.
        bytes[338..VERSION_AT].copy_from_slice(&self.timecode.unwrap_or(0).to_le_bytes());
        bytes[VERSION_AT..VERSION_AT + 2].copy_from_slice(&2u16.to_le_bytes());
        for field in bytes[LOUDNESS_AT..LOUDNESS_AT + 2 * LOUDNESS_FIELDS.len()].chunks_exact_mut(2) {
            field.copy_from_slice(&NOT_USED.to_le_bytes());
        }
        let mode = match channel_names(self.layout).len() { 1 => "mono", 2 => "stereo", _ => "multichannel" };
        bytes.extend(format!("A=PCM,F={},W=24,M={mode},T={PROGRAM}\r\n", self.sample_rate).bytes());
        bytes
    }

    /// Gives the format chunk. Above two channels it names the loudspeakers, but not beside an audio model: ITU-R (International
    /// Telecommunication Union, Radiocommunication Sector) BS.2088-2 section 2.6.2 asks for the plain form there.
    fn format(&self, channel_count: u16) -> Vec<u8> {
        let mask = match self.layout {
            Layout::Speakers(mask) if channel_count > 2 && self.model.is_none() => Some(mask),
            _ => None,
        };
        let frame_size = channel_count * 3;
        let mut bytes = if mask.is_some() { 0xFFFEu16 } else { 1 }.to_le_bytes().to_vec();
        bytes.extend(channel_count.to_le_bytes());
        bytes.extend(self.sample_rate.to_le_bytes());
        bytes.extend((self.sample_rate * u32::from(frame_size)).to_le_bytes());
        bytes.extend(frame_size.to_le_bytes());
        bytes.extend(24u16.to_le_bytes());
        if let Some(mask) = mask {
            bytes.extend(22u16.to_le_bytes());
            bytes.extend(24u16.to_le_bytes());
            bytes.extend(mask.to_le_bytes());
            bytes.extend(LINEAR_SUBFORMAT);
        }
        bytes
    }

    /// Gives the iXML chunk, and where the checksum goes in it.
    fn identity(&self) -> (Vec<u8>, usize) {
        let names = channel_names(self.layout);
        let tracks: String = names.iter().enumerate().map(|(place, name)| format!("<TRACK><CHANNEL_INDEX>{0}</CHANNEL_INDEX><INTERLEAVE_INDEX>{0}</INTERLEAVE_INDEX><NAME>{name}</NAME></TRACK>", place + 1)).collect();
        let source = self.source.map(|source| format!("<HISTORY><PARENT_UID>{source}</PARENT_UID></HISTORY>")).unwrap_or_default();
        let time = self.timecode.map(|samples| format!("<TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI>{}</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI><TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO>{}</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO><TIMESTAMP_SAMPLE_RATE>{}</TIMESTAMP_SAMPLE_RATE>", samples >> 32, samples & 0xFFFF_FFFF, self.sample_rate)).unwrap_or_default();
        let start = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML><IXML_VERSION>1.61</IXML_VERSION><PROJECT>{}</PROJECT><FILE_UID>{}</FILE_UID>{source}<SPEED><FILE_SAMPLE_RATE>{}</FILE_SAMPLE_RATE><AUDIO_BIT_DEPTH>24</AUDIO_BIT_DEPTH>{time}</SPEED><TRACK_LIST><TRACK_COUNT>{}</TRACK_COUNT>{tracks}</TRACK_LIST><WARD_BECK><AUDIO_SHA256>",
            escape_xml(self.title), self.identifier, self.sample_rate, names.len()
        );
        let checksum_at = start.len();
        (format!("{start}{:CHECKSUM_LENGTH$}</AUDIO_SHA256></WARD_BECK></BWFXML>", "").into_bytes(), checksum_at)
    }

    /// Lays out the file. An error: it would be above 4 gigabytes, which a Broadcast WAVE file cannot be.
    pub fn header(&self) -> Result<Header, String> {
        let channel_count = channel_names(self.layout).len() as u16;
        let (identity, checksum_in_identity) = self.identity();
        let mut chunks: Vec<(ChunkName, Vec<u8>)> = vec![(*b"bext", self.broadcast_extension()), (*b"fmt ", self.format(channel_count)), (*b"iXML", identity)];
        if let Some((document, allocation)) = self.model {
            chunks.push((*b"chna", allocation.write()?));
            chunks.push((*b"axml", document.write()));
        }
        let audio_length = self.sample_count * u64::from(channel_count) * 3;
        let mut lengths: Vec<(ChunkName, u64)> = chunks.iter().map(|(name, content)| (*name, content.len() as u64)).collect();
        lengths.push((*b"data", audio_length));
        let layout = lay_out(&lengths);
        if !layout.start.starts_with(b"RIFF") {
            return Err("the file would be above 4 gigabytes, which a Broadcast WAVE file cannot be: deliver it in parts".into());
        }
        let mut header = Header { bytes: layout.start, loudness_at: 0, checksum_at: 0, is_padded: audio_length % 2 == 1 };
        for (place, title) in layout.headers.iter().enumerate() {
            header.bytes.extend(title);
            let start = header.bytes.len();
            match lengths[place].0 {
                name if &name == b"bext" => header.loudness_at = (start + LOUDNESS_AT) as u64,
                name if &name == b"iXML" => header.checksum_at = (start + checksum_in_identity) as u64,
                _ => {}
            }
            let Some((_, content)) = chunks.get(place) else { continue };
            header.bytes.extend(content);
            if content.len() % 2 == 1 {
                header.bytes.push(0);
            }
        }
        Ok(header)
    }
}

/// Gives the loudness fields of the bext chunk. What was not measured, or cannot be written, is "not used".
pub(crate) fn loudness_fields(profile: &Profile) -> Vec<u8> {
    let field = |name: &&str| {
        let value = profile.measure(name).and_then(|reading| reading.value()).map(|value| (value * 100.0).round());
        value.filter(|value| (-9999.0..=9999.0).contains(value)).map_or(NOT_USED, |value| value as i16)
    };
    LOUDNESS_FIELDS.iter().flat_map(|name| field(name).to_le_bytes()).collect()
}

/// Gives the checksum of bytes in small hexadecimal letters.
pub(crate) fn checksum_of_bytes(bytes: &[u8]) -> String {
    crate::recordings::checksum_text(Sha256::new_with_prefix(bytes))
}
