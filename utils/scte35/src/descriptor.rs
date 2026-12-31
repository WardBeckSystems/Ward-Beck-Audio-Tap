// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice descriptors of SCTE (Society of Cable Telecommunications Engineers) 35: more about the splice of the command. A descriptor of another owner or tag is kept as bytes.

use crate::bits::{Reader, Writer};
use crate::{DecodeError, EncodeError, SegmentationDescriptor};

/// The owner of the descriptors of the standard: "CUEI".
pub const CUE_IDENTIFIER: u32 = 0x4355_4549;

const AVAIL: u8 = 0x00;
const TONES: u8 = 0x01;
const SEGMENTATION: u8 = 0x02;
const TIME: u8 = 0x03;
const AUDIO: u8 = 0x04;
/// The longest descriptor, after its tag and length (SCTE 35, descriptor_length).
const MAXIMUM_LENGTH: usize = 254;

/// One descriptor of a section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpliceDescriptor {
    /// avail_descriptor: who is allowed to use the break (it took the place of an analogue cue tone).
    Avail { provider_available_identifier: u32 },
    /// DTMF_descriptor (dual-tone multi-frequency): a receiver sends these telephone tones on an analogue output.
    Tones {
        /// How long before the splice the last tone ends, in tenths of a second.
        lead_time_tenths: u8,
        /// The keys `0` to `9`, `*` and `#`, at most 7.
        keys: Vec<u8>,
    },
    Segmentation(SegmentationDescriptor),
    /// time_descriptor: the time of day of the sender, in TAI (International Atomic Time).
    Time { seconds: u64, nanoseconds: u32, coordinated_universal_time_offset: u16 },
    /// audio_descriptor: the sound channels in use, at most 15.
    Audio(Vec<AudioChannel>),
    /// A descriptor that this crate does not read.
    Other { tag: u8, identifier: u32, bytes: Vec<u8> },
}

/// One entry of an audio_descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioChannel {
    pub component_tag: u8,
    /// The ISO (International Organization for Standardization) 639 language code, as sent.
    pub language: [u8; 3],
    /// The Bit_Stream_Mode of ATSC (Advanced Television Systems Committee) A/52, 3 bits.
    pub bit_stream_mode: u8,
    /// The Num_Channels code, 4 bits.
    pub channel_count_code: u8,
    pub full_service: bool,
}

impl SpliceDescriptor {
    /// Reads all descriptors of a descriptor loop.
    pub(crate) fn read_all(bytes: &[u8]) -> Result<Vec<Self>, DecodeError> {
        let mut reader = Reader::new(bytes);
        let mut descriptors = Vec::new();
        while !reader.rest().is_empty() {
            let tag = reader.byte("splice_descriptor_tag")?;
            let length = usize::from(reader.byte("descriptor_length")?);
            descriptors.push(Self::read(tag, reader.take("splice_descriptor", length)?)?);
        }
        Ok(descriptors)
    }

    /// Reads one descriptor from the bytes after its length.
    fn read(tag: u8, bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let identifier = reader.double_word("identifier")?;
        let descriptor = match (identifier, tag) {
            (CUE_IDENTIFIER, AVAIL) => SpliceDescriptor::Avail { provider_available_identifier: reader.double_word("provider_avail_id")? },
            (CUE_IDENTIFIER, TONES) => {
                let lead_time_tenths = reader.byte("preroll")?;
                let count = reader.bits("dtmf_count", 3)? as usize;
                reader.bits("reserved", 5)?;
                SpliceDescriptor::Tones { lead_time_tenths, keys: reader.take("DTMF_char", count)?.to_vec() }
            }
            (CUE_IDENTIFIER, SEGMENTATION) => SpliceDescriptor::Segmentation(SegmentationDescriptor::read(&mut reader)?),
            (CUE_IDENTIFIER, TIME) => SpliceDescriptor::Time {
                seconds: reader.bits("TAI_seconds", 48)?,
                nanoseconds: reader.double_word("TAI_ns")?,
                coordinated_universal_time_offset: reader.word("UTC_offset")?,
            },
            (CUE_IDENTIFIER, AUDIO) => {
                let count = reader.bits("audio_count", 4)?;
                reader.bits("reserved", 4)?;
                SpliceDescriptor::Audio((0..count).map(|_| AudioChannel::read(&mut reader)).collect::<Result<_, _>>()?)
            }
            _ => return Ok(SpliceDescriptor::Other { tag, identifier, bytes: reader.rest().to_vec() }),
        };
        if reader.bytes_read() != bytes.len() {
            return Err(DecodeError::DescriptorLength { tag, length: bytes.len(), read: reader.bytes_read() });
        }
        Ok(descriptor)
    }

    /// Gives the tag and the owner.
    fn tag_and_identifier(&self) -> (u8, u32) {
        match self {
            SpliceDescriptor::Avail { .. } => (AVAIL, CUE_IDENTIFIER),
            SpliceDescriptor::Tones { .. } => (TONES, CUE_IDENTIFIER),
            SpliceDescriptor::Segmentation(_) => (SEGMENTATION, CUE_IDENTIFIER),
            SpliceDescriptor::Time { .. } => (TIME, CUE_IDENTIFIER),
            SpliceDescriptor::Audio(_) => (AUDIO, CUE_IDENTIFIER),
            SpliceDescriptor::Other { tag, identifier, .. } => (*tag, *identifier),
        }
    }

    /// Adds the descriptor, with its tag and length, to a descriptor loop.
    pub(crate) fn write(&self, descriptor_loop: &mut Vec<u8>) -> Result<(), EncodeError> {
        let (tag, identifier) = self.tag_and_identifier();
        let mut writer = Writer::default();
        writer.bits("identifier", identifier.into(), 32)?;
        self.write_fields(&mut writer)?;
        let bytes = writer.finish();
        if bytes.len() > MAXIMUM_LENGTH {
            return Err(EncodeError::OutOfRange { field: "descriptor_length", value: bytes.len() as u64, maximum: MAXIMUM_LENGTH as u64 });
        }
        descriptor_loop.extend_from_slice(&[tag, bytes.len() as u8]);
        descriptor_loop.extend_from_slice(&bytes);
        Ok(())
    }

    fn write_fields(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        match self {
            SpliceDescriptor::Avail { provider_available_identifier } => writer.bits("provider_avail_id", (*provider_available_identifier).into(), 32),
            SpliceDescriptor::Tones { lead_time_tenths, keys } => {
                writer.bits("preroll", (*lead_time_tenths).into(), 8)?;
                writer.bits("dtmf_count", keys.len() as u64, 3)?;
                writer.reserved(5)?;
                writer.bytes(keys);
                Ok(())
            }
            SpliceDescriptor::Segmentation(segmentation) => segmentation.write(writer),
            SpliceDescriptor::Time { seconds, nanoseconds, coordinated_universal_time_offset } => {
                writer.bits("TAI_seconds", *seconds, 48)?;
                writer.bits("TAI_ns", (*nanoseconds).into(), 32)?;
                writer.bits("UTC_offset", (*coordinated_universal_time_offset).into(), 16)
            }
            SpliceDescriptor::Audio(channels) => {
                writer.bits("audio_count", channels.len() as u64, 4)?;
                writer.reserved(4)?;
                channels.iter().try_for_each(|channel| channel.write(writer))
            }
            SpliceDescriptor::Other { tag: tag @ AVAIL..=AUDIO, identifier: CUE_IDENTIFIER, .. } => Err(EncodeError::KnownType(*tag)),
            SpliceDescriptor::Other { bytes, .. } => {
                writer.bytes(bytes);
                Ok(())
            }
        }
    }
}

impl AudioChannel {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        Ok(AudioChannel {
            component_tag: reader.byte("component_tag")?,
            language: [reader.byte("ISO_code")?, reader.byte("ISO_code")?, reader.byte("ISO_code")?],
            bit_stream_mode: reader.bits("Bit_Stream_Mode", 3)? as u8,
            channel_count_code: reader.bits("Num_Channels", 4)? as u8,
            full_service: reader.flag("Full_Srvc_Audio")?,
        })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("component_tag", self.component_tag.into(), 8)?;
        writer.bytes(&self.language);
        writer.bits("Bit_Stream_Mode", self.bit_stream_mode.into(), 3)?;
        writer.bits("Num_Channels", self.channel_count_code.into(), 4)?;
        writer.flag(self.full_service)
    }
}
