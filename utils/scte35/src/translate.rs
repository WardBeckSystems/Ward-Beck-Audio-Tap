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
//! | insert_segmentation_descriptor_request_data 0x010B | segmentation_descriptor of the command before it |
//! | lead time (pre_roll_time), milliseconds | pts_time = reference time + 90 ticks for each, with the wrap at 33 bits |
//! | break_duration, tenths of a second | break_duration, 9000 ticks for each; 0: not told |
//! | duration, seconds, and duration_extension_frames | segmentation_duration, 90000 ticks for each second; 0: not told |
//! | unique_program_id, avail_num, avails_expected, segmentation identifier | the same |
//!
//! A presentation time (pts_time) is a time of the 90 kHz clock.

use std::fmt;

use wbs_anc_wire::scte104::{self, operation, Message, Operation, Segmentation, SpliceType, Timestamp};

use crate::{
    add_ticks, BreakDuration, DeliveryRestrictions, Direction, SegmentationDescriptor, SegmentationDetails, SegmentationUpid, SpliceCommand,
    SpliceDescriptor, SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, TICKS_PER_SECOND,
};

const TICKS_PER_MILLISECOND: u64 = TICKS_PER_SECOND / 1000;
const TICKS_PER_TENTH: u64 = TICKS_PER_SECOND / 10;
/// The data length of a splice_request_data, without the not_an_entry_flag that newer senders add.
const SPLICE_REQUEST_LENGTH: usize = 14;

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
    let mut commands: Vec<(SpliceCommand, Vec<SpliceDescriptor>)> = Vec::new();
    let mut remarks = Vec::new();
    for operation in &message.operations {
        match &without_entry_flag(operation) {
            Operation::SpliceInsert(request) => commands.push((splice_insert(request, reference, &mut remarks)?, Vec::new())),
            Operation::SpliceNull => commands.push((SpliceCommand::SpliceNull, Vec::new())),
            Operation::TimeSignal { lead_time_milliseconds } => {
                let presentation_time = Some(after_lead_time(reference, *lead_time_milliseconds));
                commands.push((SpliceCommand::TimeSignal { presentation_time }, Vec::new()));
            }
            Operation::Segmentation(request) => {
                let (_, descriptors) = commands.last_mut().ok_or(TranslateError::SegmentationWithoutCommand)?;
                descriptors.push(SpliceDescriptor::Segmentation(segmentation(request, timing.frame_rate)?));
            }
            Operation::Unknown {
                operation_identifier:
                    identifier @ (operation::SPLICE_REQUEST
                    | operation::SPLICE_NULL
                    | operation::TIME_SIGNAL
                    | operation::INSERT_SEGMENTATION_DESCRIPTOR),
                ..
            } => return Err(TranslateError::Malformed(*identifier)),
            Operation::Unknown { operation_identifier, .. } => remarks.push(Remark::OperationSkipped(*operation_identifier)),
        }
    }
    let sections = commands.into_iter().map(|(command, descriptors)| SpliceInformationSection::new(command, descriptors)).collect();
    Ok(Translation { sections, remarks })
}

/// Reads a splice_request_data that has the not_an_entry_flag after its fields; any other operation stays as it is.
///
/// Why: wbs-anc-wire before M5040-ANC f361393 gives such a request as unknown bytes. SCTE 35 has no such flag.
fn without_entry_flag(operation: &Operation) -> Operation {
    let Operation::Unknown { operation_identifier: identifier @ operation::SPLICE_REQUEST, data } = operation else { return operation.clone() };
    if data.len() != SPLICE_REQUEST_LENGTH + 1 {
        return operation.clone();
    }
    let shorter = Operation::Unknown { operation_identifier: *identifier, data: data[..SPLICE_REQUEST_LENGTH].to_vec() };
    match scte104::decode(&scte104::encode(&Message::of(0, shorter))) {
        Ok((message, _)) => message.operations.into_iter().next().unwrap_or_else(|| operation.clone()),
        Err(_) => operation.clone(),
    }
}

fn after_lead_time(reference: u64, lead_time_milliseconds: u16) -> u64 {
    add_ticks(reference, u64::from(lead_time_milliseconds) * TICKS_PER_MILLISECOND)
}

fn splice_insert(request: &scte104::SpliceInsert, reference: u64, remarks: &mut Vec<Remark>) -> Result<SpliceCommand, TranslateError> {
    let splice_type = SpliceType::of(request.splice_type).ok_or(TranslateError::SpliceType(request.splice_type))?;
    let direction = if splice_type.starts() { Direction::Out } else { Direction::In };
    let point = match splice_type {
        SpliceType::StartImmediate | SpliceType::EndImmediate => SplicePoint::ProgramImmediate,
        _ => SplicePoint::Program { presentation_time: Some(after_lead_time(reference, request.lead_time_milliseconds)) },
    };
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
        // wbs-anc-wire does not read the sub-segment fields of a newer request yet (tools issue 200).
        sub_segments: None,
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
