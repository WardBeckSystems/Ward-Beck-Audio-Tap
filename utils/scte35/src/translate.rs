// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SCTE (Society of Cable Telecommunications Engineers) 104 requests made into SCTE 35 sections: the work of the
//! injector between the automation system and the multiplexer.
//!
//! The input is the message as `wbs_anc_wire::scte104` reads it, not the ancillary packet. So it does not matter here if
//! that crate handles the ST 2010 payload descriptor before the message.
//!
//! | SCTE 104 | SCTE 35 |
//! |---|---|
//! | splice_request_data 0x0101 | splice_insert |
//! | splice_null 0x0102 | splice_null |
//! | time_signal_request_data 0x0104 | time_signal |
//! | insert_segmentation_descriptor_request_data 0x010B | segmentation_descriptor of the command before it, with the sub-segment fields when the request has them |
//! | insert_descriptor_request_data 0x0108 | the descriptors in it, of the command before it |
//! | insert_DTMF_descriptor_request_data 0x0109 (dual-tone multi-frequency) | DTMF_descriptor of the command before it |
//! | insert_avail_descriptor_request_data 0x010A | an avail_descriptor for each identifier, of the command before it |
//! | insert_tier_data 0x010F | tier of the section of the command before it |
//! | insert_time_descriptor 0x0110 | time_descriptor of the command before it |
//! | proprietary_command_request_data 0x010C | nothing: a remark. It is an order to the injector itself |
//! | lead time (pre_roll_time), milliseconds | pts_time = reference time + 90 ticks for each, with the wrap at 33 bits. 0 on a normal start or end: splice_immediate |
//! | break_duration, tenths of a second | break_duration, 9000 ticks for each; 0: not told |
//! | duration, seconds, and duration_extension_frames | segmentation_duration, 90000 ticks for each second; 0: not told |
//! | unique_program_id, avail_num, avails_expected, segmentation identifier | the same |
//!
//! A presentation time (pts_time) is a time of the 90 kHz clock.
//!
//! What this rests on: ANSI/SCTE 104 2023 (a free download from scte.org, read on 2026-12-31).
//! - A descriptor, a tier or a time descriptor belongs to the Normal request placed earlier in the same message: sections 9.8.5, 9.8.9 and 9.8.10.
//! - A message without a timestamp counts its lead time from the arrival of its last byte: section 8.2.3.1. Here that is `carried_at`.
//! - A lead time of 0 on a normal start or end gives splice_immediate: the semantics of pre_roll_time in section 9.3.1.1. The smallest
//!   lead time that is not 0 is 4000 milliseconds (section 12.3); a shorter one is still translated as sent, and [`Remark::LeadTimeUnderMinimum`] tells it.
//! - auto_return is set only with a break_duration that is not 0, and a break_duration of 0 is not written: the same section.
//! - A section without insert_tier_data has tier 0xFFF: section 9.8.9.
//! - The standard is silent on a proprietary command (0x010C) in SCTE 35: here it makes no section, and a remark.

use std::fmt;

use wbs_anc_wire::scte104::{self, operation, Addition, Message, Operation, Segmentation, SpliceType, Timestamp, LARGEST_TIER};

use crate::{
    add_ticks, BreakDuration, DeliveryRestrictions, Direction, SectionBody, SegmentationDescriptor, SegmentationDetails, SegmentationUpid, SpliceCommand,
    SpliceDescriptor, SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, SubSegments, TICKS_PER_SECOND, TIME_MASK,
};

const TICKS_PER_MILLISECOND: u64 = TICKS_PER_SECOND / 1000;
const TICKS_PER_TENTH: u64 = TICKS_PER_SECOND / 10;
const NANOSECONDS_PER_SECOND: u32 = 1_000_000_000;
/// The smallest lead time that is not 0, in milliseconds (ANSI/SCTE 104 2023, section 12.3).
pub const MINIMUM_LEAD_TIME_MILLISECONDS: u16 = 4000;

/// The clock of the stream that the sections go into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    /// The presentation time of the picture that carried the message. The lead time of a message without a timestamp counts from it.
    pub carried_at: u64,
    /// The presentation time of the moment that the message's timestamp names. The lead time of a message with a timestamp counts from
    /// it. Only the caller can know it; without it such a message is refused, not sent at a wrong time.
    pub timestamp_at: Option<u64>,
    /// Needed only for a duration with extra frames.
    pub frame_rate: Option<FrameRate>,
}

impl Timing {
    /// Gives the presentation time of a UTC (Coordinated Universal Time) timestamp, for [`Timing::timestamp_at`]. `now`: the seconds of UTC since
    /// 1970 at `carried_at`. None: the message has no UTC timestamp, or it is over half a turn of the 33-bit clock away (about 13 hours).
    ///
    /// Why not VITC (Vertical Interval Timecode) and GPI (General Purpose Interface): only the caller knows the timecode of its picture and its contacts.
    pub fn presentation_time_of(timestamp: &Timestamp, carried_at: u64, now: f64) -> Option<u64> {
        let ticks = (timestamp.coordinated_seconds(now)? - now) * TICKS_PER_SECOND as f64;
        let turn = TIME_MASK as f64 + 1.0;
        (ticks.abs() < turn / 2.0).then(|| add_ticks(carried_at, ticks.round().rem_euclid(turn) as u64))
    }
}

/// The pictures in a number of seconds: 30000 in 1001, or 25 in 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRate {
    pub frames: u32,
    pub seconds: u32,
}

/// What a message gives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Translation {
    /// In the order of the message.
    pub sections: Vec<SpliceInformationSection>,
    /// What the sections do not carry. Tell it in the log.
    pub remarks: Vec<Remark>,
}

/// A part of a message that is not in its sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remark {
    /// An operation that is not translated: its identifier.
    OperationSkipped(u16),
    /// This event asks for an automatic return but gives no length for the break. The return is not in the section, so
    /// the break needs a cue in.
    AutomaticReturnWithoutDuration(u32),
    /// This event has a lead time under the 4000 milliseconds that SCTE 104 asks for (section 12.3): a splicer may be too late for it.
    /// The section is made as asked.
    LeadTimeUnderMinimum(u32),
}

/// Why a message is not translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateError {
    /// The message asks for a version of SCTE 35 that is not 0.
    ProtocolVersion(u8),
    /// The message has a timestamp, and [`Timing::timestamp_at`] is not given.
    TimestampNotResolved,
    /// The splice_insert_type is not 1 to 5.
    SpliceType(u8),
    /// An operation that this file translates has data that cannot be read: its identifier.
    Malformed(u16),
    /// A segmentation descriptor with no command before it.
    SegmentationWithoutCommand,
    /// Another descriptor, or a tier, with no command before it: the identifier of the operation.
    AdditionWithoutCommand(u16),
    /// A duration has extra frames, and [`Timing::frame_rate`] is not given or is 0.
    FrameRateNeeded,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TranslateError::ProtocolVersion(version) => write!(formatter, "SCTE 35 protocol version {version}: only 0 is known"),
            TranslateError::TimestampNotResolved => write!(formatter, "the message has a timestamp, and its place in the stream is not known"),
            TranslateError::SpliceType(number) => write!(formatter, "splice_insert_type {number}: only 1 to 5 exist"),
            TranslateError::Malformed(identifier) => write!(formatter, "the data of operation {identifier:#06X} cannot be read"),
            TranslateError::SegmentationWithoutCommand => write!(formatter, "a segmentation descriptor has no command before it"),
            TranslateError::AdditionWithoutCommand(identifier) => write!(formatter, "operation {identifier:#06X} has no command before it"),
            TranslateError::FrameRateNeeded => write!(formatter, "a duration has extra frames, and the frame rate is not known"),
        }
    }
}

impl std::error::Error for TranslateError {}

/// Makes the SCTE 35 sections of an SCTE 104 message. A message with an error gives no section at all.
pub fn translate(message: &Message, timing: &Timing) -> Result<Translation, TranslateError> {
    if message.scte35_protocol_version != 0 {
        return Err(TranslateError::ProtocolVersion(message.scte35_protocol_version));
    }
    let reference = match message.timestamp {
        Timestamp::None => timing.carried_at,
        _ => timing.timestamp_at.ok_or(TranslateError::TimestampNotResolved)?,
    };
    let mut sections: Vec<SpliceInformationSection> = Vec::new();
    let mut remarks = Vec::new();
    for operation in &message.operations {
        match operation {
            Operation::SpliceInsert(request) => sections.push(section(splice_insert(request, reference, &mut remarks)?)),
            Operation::SpliceNull => sections.push(section(SpliceCommand::SpliceNull)),
            Operation::TimeSignal { lead_time_milliseconds } => {
                let presentation_time = Some(after_lead_time(reference, *lead_time_milliseconds));
                sections.push(section(SpliceCommand::TimeSignal { presentation_time }));
            }
            Operation::Segmentation(request) => {
                let section = sections.last_mut().ok_or(TranslateError::SegmentationWithoutCommand)?;
                attach(section, vec![SpliceDescriptor::Segmentation(segmentation(request, timing.frame_rate)?)]);
            }
            Operation::Addition(Addition::Proprietary(_)) => remarks.push(Remark::OperationSkipped(operation::PROPRIETARY_COMMAND)),
            Operation::Addition(addition) => {
                let section = sections.last_mut().ok_or(TranslateError::AdditionWithoutCommand(addition.operation_identifier()))?;
                add(section, addition).ok_or(TranslateError::Malformed(addition.operation_identifier()))?;
            }
            // The reader gives an operation that it knows as unknown bytes when its length is wrong.
            Operation::Unknown { operation_identifier, .. } if operation::is_known(*operation_identifier) => return Err(TranslateError::Malformed(*operation_identifier)),
            Operation::Unknown { operation_identifier, .. } => remarks.push(Remark::OperationSkipped(*operation_identifier)),
        }
    }
    Ok(Translation { sections, remarks })
}

fn section(command: SpliceCommand) -> SpliceInformationSection {
    SpliceInformationSection::new(command, Vec::new())
}

fn attach(section: &mut SpliceInformationSection, descriptors: Vec<SpliceDescriptor>) {
    // Every section of this file is clear.
    if let SectionBody::Clear(body) = &mut section.body {
        body.descriptors.extend(descriptors);
    }
}

/// Puts what an operation adds into the section of the command before it. None: its values do not fit in SCTE 35.
fn add(section: &mut SpliceInformationSection, addition: &Addition) -> Option<()> {
    let descriptors = match addition {
        Addition::Descriptor(insert) => {
            insert.descriptors()?;
            // Each must be a whole descriptor of SCTE 35 also inside, or no receiver can read the section.
            SpliceDescriptor::read_all(&insert.images).ok()?
        }
        Addition::Tones(tones) => {
            tones.are_valid().then_some(())?;
            vec![SpliceDescriptor::Tones { lead_time_tenths: tones.lead_time_tenths, keys: tones.keys.clone() }]
        }
        Addition::Availables(identifiers) => identifiers.iter().map(|identifier| SpliceDescriptor::Avail { provider_available_identifier: *identifier }).collect(),
        Addition::Time(time) => {
            (time.nanoseconds < NANOSECONDS_PER_SECOND).then_some(())?;
            vec![SpliceDescriptor::Time {
                seconds: time.seconds,
                nanoseconds: time.nanoseconds,
                coordinated_universal_time_offset: time.coordinated_universal_time_offset,
            }]
        }
        Addition::Tier(tier) => {
            section.tier = (*tier <= LARGEST_TIER).then_some(*tier)?;
            Vec::new()
        }
        Addition::Proprietary(_) => Vec::new(),
    };
    attach(section, descriptors);
    Some(())
}

fn after_lead_time(reference: u64, lead_time_milliseconds: u16) -> u64 {
    add_ticks(reference, u64::from(lead_time_milliseconds) * TICKS_PER_MILLISECOND)
}

fn splice_insert(request: &scte104::SpliceInsert, reference: u64, remarks: &mut Vec<Remark>) -> Result<SpliceCommand, TranslateError> {
    let splice_type = SpliceType::of(request.splice_type).ok_or(TranslateError::SpliceType(request.splice_type))?;
    let direction = if splice_type.starts() { Direction::Out } else { Direction::In };
    let point = match splice_type {
        SpliceType::StartImmediate | SpliceType::EndImmediate => SplicePoint::ProgramImmediate,
        // a normal start or end with no lead time is immediate too (section 9.3.1.1 of SCTE 104)
        SpliceType::StartNormal | SpliceType::EndNormal if request.lead_time_milliseconds == 0 => SplicePoint::ProgramImmediate,
        _ => SplicePoint::Program { presentation_time: Some(after_lead_time(reference, request.lead_time_milliseconds)) },
    };
    if matches!(splice_type, SpliceType::StartNormal | SpliceType::EndNormal) && (1..MINIMUM_LEAD_TIME_MILLISECONDS).contains(&request.lead_time_milliseconds) {
        remarks.push(Remark::LeadTimeUnderMinimum(request.event_identifier));
    }
    if splice_type.starts() && request.auto_return && request.break_duration_tenths == 0 {
        remarks.push(Remark::AutomaticReturnWithoutDuration(request.event_identifier));
    }
    // Only the start of a break has a length.
    let break_duration = (splice_type.starts() && request.break_duration_tenths != 0).then(|| BreakDuration {
        auto_return: request.auto_return,
        duration: u64::from(request.break_duration_tenths) * TICKS_PER_TENTH,
    });
    let details = (splice_type != SpliceType::Cancel).then_some(SpliceInsertDetails {
        direction,
        // SCTE 104 does not say if the identifier follows the rules for its source, so neither does the section.
        event_identifier_compliance_flag: true,
        point,
        break_duration,
        unique_program_identifier: request.unique_program_identifier,
        available_number: request.available_number,
        availables_expected: request.availables_expected,
    });
    Ok(SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: request.event_identifier, details }))
}

fn segmentation(request: &Segmentation, frame_rate: Option<FrameRate>) -> Result<SegmentationDescriptor, TranslateError> {
    let details = if request.cancel { None } else { Some(segmentation_details(request, frame_rate)?) };
    Ok(SegmentationDescriptor { event_identifier: request.event_identifier, event_identifier_compliance_flag: true, details })
}

fn segmentation_details(request: &Segmentation, frame_rate: Option<FrameRate>) -> Result<SegmentationDetails, TranslateError> {
    let duration = u64::from(request.duration_seconds) * TICKS_PER_SECOND + extra_frames(request.duration_extension_frames, frame_rate)?;
    // The field has two bits in SCTE 35.
    if request.device_restrictions > 3 {
        return Err(TranslateError::Malformed(operation::INSERT_SEGMENTATION_DESCRIPTOR));
    }
    Ok(SegmentationDetails {
        components: None,
        duration: (duration != 0).then_some(duration),
        delivery_restrictions: (!request.delivery_not_restricted).then_some(DeliveryRestrictions {
            web_delivery_allowed: request.web_delivery_allowed,
            no_regional_blackout: request.no_regional_blackout,
            archive_allowed: request.archive_allowed,
            device_restrictions: request.device_restrictions,
        }),
        upid: SegmentationUpid { upid_type: request.upid_type, bytes: request.upid.clone() },
        type_identifier: request.type_identifier,
        segment_number: request.segment_number,
        segments_expected: request.segments_expected,
        // as the request has them, also on a type that SCTE 35 gives no such fields: the judge of M5040-ANC tells that
        sub_segments: request.sub_segments.map(|sub_segments| SubSegments { number: sub_segments.number, expected: sub_segments.expected }),
        additional_bytes: Vec::new(),
    })
}

/// Gives the ticks of a number of frames, to the nearest tick.
fn extra_frames(frames: u8, frame_rate: Option<FrameRate>) -> Result<u64, TranslateError> {
    if frames == 0 {
        return Ok(0);
    }
    let frame_rate = frame_rate.filter(|frame_rate| frame_rate.frames != 0).ok_or(TranslateError::FrameRateNeeded)?;
    let ticks = u128::from(frames) * u128::from(TICKS_PER_SECOND) * u128::from(frame_rate.seconds);
    let rate = u128::from(frame_rate.frames);
    Ok(((ticks + rate / 2) / rate) as u64)
}
