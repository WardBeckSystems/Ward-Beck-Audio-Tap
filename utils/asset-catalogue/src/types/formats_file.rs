// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads the technical format from the headers of a WAVE file: the chunk `fmt `, and the chunk `bext` of a Broadcast WAVE
//! file (EBU (European Broadcasting Union) Tech 3285). The names of the technical attributes are those of MediaInfo.

use super::{AttributeValue, Audio, Container, EditUnits, TechnicalAttribute, TechnicalFormat};
use crate::entry::FileFacts;
use crate::shared::Term;

/// The term "wav" of the EBU container classification scheme.
const WAVE_TERM: &str = "https://www.ebu.ch/metadata/cs/ebu_ContainerFormatCS.xml#7.1.4";
/// The term "Linear PCM" of the EBU audio compression classification scheme.
const PULSE_CODE_TERM: &str = "https://www.ebu.ch/metadata/cs/ebu_AudioCompressionCodeCS.xml#11";
/// The format tags of the chunk `fmt `.
const INTEGER_SAMPLES: u16 = 1;
const FLOAT_SAMPLES: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;
/// The end of the identifier in an extensible chunk `fmt ` that starts with one of the tags above.
const TAG_IDENTIFIER_END: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];
/// Where the time reference and the version are in the chunk `bext`.
const TIME_REFERENCE_AT: usize = 338;
const VERSION_AT: usize = 346;

/// Gives a number of two or four bytes in `chunk`. None: the chunk is too short.
fn number(chunk: &[u8], at: usize, length: usize) -> Option<i64> {
    let bytes = chunk.get(at..at + length)?;
    Some(bytes.iter().rev().fold(0, |number, byte| number << 8 | i64::from(*byte)))
}

/// Gives the number when it is more than 0. Why: a header with a 0 there does not say it.
fn said(number: i64) -> Option<i64> {
    (number > 0).then_some(number)
}

fn attribute(name: &str, value: AttributeValue, unit: Option<&str>) -> TechnicalAttribute {
    TechnicalAttribute { name: name.into(), value, unit: unit.map(str::to_string) }
}

/// The part of an extensible chunk `fmt `.
struct Extension {
    tag: u16,
    valid_bits: i64,
    channel_mask: i64,
}

/// Reads the part that an extensible chunk has more. None: it is not extensible, or its format has no tag.
fn extension(format: &[u8]) -> Option<Extension> {
    if number(format, 0, 2)? != i64::from(EXTENSIBLE) || format.get(26..40)? != TAG_IDENTIFIER_END {
        return None;
    }
    Some(Extension { tag: number(format, 24, 2)? as u16, valid_bits: number(format, 18, 2)?, channel_mask: number(format, 20, 4)? })
}

/// Reads the chunk `fmt `. None: it is too short to say anything.
fn audio(format: &[u8], length: Option<u64>) -> Option<(Audio, Option<i64>)> {
    let (tag, channels, rate, byte_rate, frame_size, bits) = (number(format, 0, 2)? as u16, number(format, 2, 2)?, number(format, 4, 4)?, number(format, 8, 4)?, number(format, 12, 2)?, number(format, 14, 2)?);
    let extension = extension(format);
    let tag = extension.as_ref().map_or(tag, |extension| extension.tag);
    let is_linear = matches!(tag, INTEGER_SAMPLES | FLOAT_SAMPLES);
    let valid_bits = extension.as_ref().map(|extension| extension.valid_bits).filter(|valid| (1..=bits).contains(valid)).unwrap_or(bits);
    let mut attributes = Vec::new();
    if is_linear {
        attributes.push(attribute("Endianness", AttributeValue::Text("Little".into()), None));
    }
    if tag == INTEGER_SAMPLES && bits > 0 {
        // Eight bits or fewer are kept without a sign in a WAVE file.
        attributes.push(attribute("Sign", AttributeValue::Text(if bits <= 8 { "Unsigned" } else { "Signed" }.into()), None));
    }
    attributes.push(attribute("FormatTag", AttributeValue::Integer(i64::from(tag)), None));
    if valid_bits != bits {
        attributes.push(attribute("SampleContainerSize", AttributeValue::Integer(bits), Some("bit")));
    }
    if let Some(mask) = extension.and_then(|extension| said(extension.channel_mask)) {
        attributes.push(attribute("ChannelMask", AttributeValue::Integer(mask), None));
    }
    let stream_size = length.and_then(|length| i64::try_from(length).ok());
    attributes.extend(stream_size.map(|size| attribute("StreamSize", AttributeValue::Integer(size), Some("byte"))));
    let audio = Audio {
        name: is_linear.then(|| "PCM".into()),
        encoding: is_linear.then(|| Term { label: Some("PCM".into()), definition: Some("Linear pulse code modulation".into()), link: Some(PULSE_CODE_TERM.into()), ..Term::default() }),
        track_configuration: None,
        sampling_rate: said(rate),
        sample_size: said(valid_bits),
        sample_type: match tag {
            INTEGER_SAMPLES => Some("integer".into()),
            FLOAT_SAMPLES => Some("float".into()),
            _ => None,
        },
        bit_rate: said(if is_linear { rate * frame_size * 8 } else { byte_rate * 8 }),
        bit_rate_mode: is_linear.then(|| "constant".into()),
        channels: said(channels),
        attributes,
    };
    // Only linear samples: elsewhere a block has more than one frame.
    let frames = stream_size.filter(|_| is_linear && frame_size > 0).map(|size| size / frame_size);
    Some((audio, frames))
}

/// Gives what the file says of its format.
pub(super) fn read(facts: &FileFacts) -> Option<TechnicalFormat> {
    let (audio, frames) = audio(facts.format, facts.audio_length)?;
    let is_broadcast = !facts.broadcast.is_empty();
    let on_timeline = |units: i64| audio.sampling_rate.map(|rate| EditUnits { units, rate });
    let start = number(facts.broadcast, TIME_REFERENCE_AT, 8).filter(|samples| *samples >= 0).and_then(on_timeline);
    let version = number(facts.broadcast, VERSION_AT, 2).map(|version| attribute("BroadcastExtensionVersion", AttributeValue::Integer(version), None));
    let container = Container {
        name: Some(if is_broadcast { "Broadcast WAVE" } else { "WAVE" }.into()),
        encoding: Some(Term { label: Some("WAVE".into()), link: Some(WAVE_TERM.into()), ..Term::default() }),
        attributes: version.into_iter().collect(),
    };
    Some(TechnicalFormat {
        format_id: Some(format!("urn:uuid:{}#format", facts.asset)),
        container: Some(container),
        duration: frames.and_then(on_timeline),
        audio: Some(audio),
        file_size: facts.file_length.and_then(|length| i64::try_from(length).ok()),
        mime_type: Some("audio/vnd.wave".into()),
        start,
        ..TechnicalFormat::default()
    })
}
