// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice_schedule command of SCTE (Society of Cable Telecommunications Engineers) 35: a list of the breaks that will come, each with
//! the time of day of its splice (WardBeckSystems/WBSps.ca-Site-building-tools#198).
//!
//! ```text
//! splice_count (8), then for each event:
//!   splice_event_id (32)  splice_event_cancel_indicator (1)  event_id_compliance_flag (1)  reserved (6)
//!   when not cancelled:
//!     out_of_network_indicator (1)  program_splice_flag (1)  duration_flag (1)  reserved (5)
//!     the whole programme: utc_splice_time (32)
//!     else: component_count (8), then for each: component_tag (8)  utc_splice_time (32)
//!     with a duration: auto_return (1)  reserved (6)  duration (33)
//!     unique_program_id (16)  avail_num (8)  avails_expected (8)
//! ```
//!
//! The times are not presentation times: a utc_splice_time is the seconds since 6 January 1980, 00:00 UTC (Coordinated Universal Time).
//! Where the layout comes from: ANSI/SCTE 35 2023r1, the table of splice_schedule(), read from a copy of the syntax tables (the text of
//! the standard itself could not be fetched from scte.org on 2026-12-31). No reference vector of Comcast/scte35-go has this command.

use crate::bits::{Reader, Writer};
use crate::{BreakDuration, DecodeError, Direction, EncodeError};

/// The seconds between 1 January 1970 and 6 January 1980, where a utc_splice_time counts from.
pub const SECONDS_FROM_1970_TO_1980: u64 = 315_964_800;

/// One splice_schedule: the breaks that will come.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpliceSchedule {
    /// At most 255: the count has 8 bits.
    pub events: Vec<ScheduledSplice>,
}

/// One event of a splice_schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledSplice {
    pub event_identifier: u32,
    /// The event_id_compliance_flag as sent. Older senders always set this bit: it was a reserved bit before.
    pub event_identifier_compliance_flag: bool,
    /// `None`: the event is cancelled.
    pub details: Option<ScheduledSpliceDetails>,
}

/// What a scheduled event that is not a cancellation says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledSpliceDetails {
    pub direction: Direction,
    pub point: ScheduledPoint,
    pub break_duration: Option<BreakDuration>,
    pub unique_program_identifier: u16,
    /// The number of this avail (a break that can be sold) in the programme. 0: not used.
    pub available_number: u8,
    pub availables_expected: u8,
}

/// Where a scheduled event splices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledPoint {
    /// The whole programme, at this utc_splice_time.
    Program { splice_time: u32 },
    /// Each listed elementary stream at its own utc_splice_time (component_tag, utc_splice_time). The list may be empty.
    Components(Vec<(u8, u32)>),
}

impl ScheduledPoint {
    /// Gives the first splice time as seconds since 1970, with no leap second counted, or `None` for an empty component list.
    ///
    /// Why "no leap second counted": the standard says that a utc_splice_time converts to the time of day without the offset between
    /// the satellite time and UTC, so a receiver adds only the seconds to 1980.
    pub fn seconds_since_1970(&self) -> Option<u64> {
        let splice_time = match self {
            ScheduledPoint::Program { splice_time } => *splice_time,
            ScheduledPoint::Components(components) => components.first()?.1,
        };
        Some(u64::from(splice_time) + SECONDS_FROM_1970_TO_1980)
    }
}

impl SpliceSchedule {
    pub(crate) fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let count = reader.byte("splice_count")?;
        let events = (0..count).map(|_| ScheduledSplice::read(reader)).collect::<Result<_, DecodeError>>()?;
        Ok(SpliceSchedule { events })
    }

    pub(crate) fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("splice_count", self.events.len() as u64, 8)?;
        self.events.iter().try_for_each(|event| event.write(writer))
    }
}

impl ScheduledSplice {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let event_identifier = reader.double_word("splice_event_id")?;
        let cancelled = reader.flag("splice_event_cancel_indicator")?;
        let event_identifier_compliance_flag = reader.flag("event_id_compliance_flag")?;
        reader.bits("reserved", 6)?;
        let details = if cancelled { None } else { Some(ScheduledSpliceDetails::read(reader)?) };
        Ok(ScheduledSplice { event_identifier, event_identifier_compliance_flag, details })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("splice_event_id", self.event_identifier.into(), 32)?;
        writer.flag(self.details.is_none())?;
        writer.flag(self.event_identifier_compliance_flag)?;
        writer.reserved(6)?;
        self.details.as_ref().map_or(Ok(()), |details| details.write(writer))
    }
}

impl ScheduledSpliceDetails {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let out_of_network = reader.flag("out_of_network_indicator")?;
        let whole_program = reader.flag("program_splice_flag")?;
        let has_duration = reader.flag("duration_flag")?;
        reader.bits("reserved", 5)?;
        let point = if whole_program {
            ScheduledPoint::Program { splice_time: reader.double_word("utc_splice_time")? }
        } else {
            let count = reader.byte("component_count")?;
            ScheduledPoint::Components((0..count).map(|_| Ok((reader.byte("component_tag")?, reader.double_word("utc_splice_time")?))).collect::<Result<_, DecodeError>>()?)
        };
        Ok(ScheduledSpliceDetails {
            direction: if out_of_network { Direction::Out } else { Direction::In },
            point,
            break_duration: if has_duration { Some(BreakDuration::read(reader)?) } else { None },
            unique_program_identifier: reader.word("unique_program_id")?,
            available_number: reader.byte("avail_num")?,
            availables_expected: reader.byte("avails_expected")?,
        })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.flag(self.direction == Direction::Out)?;
        writer.flag(matches!(self.point, ScheduledPoint::Program { .. }))?;
        writer.flag(self.break_duration.is_some())?;
        writer.reserved(5)?;
        match &self.point {
            ScheduledPoint::Program { splice_time } => writer.bits("utc_splice_time", (*splice_time).into(), 32)?,
            ScheduledPoint::Components(components) => {
                writer.bits("component_count", components.len() as u64, 8)?;
                for (component_tag, splice_time) in components {
                    writer.bits("component_tag", (*component_tag).into(), 8)?;
                    writer.bits("utc_splice_time", (*splice_time).into(), 32)?;
                }
            }
        }
        if let Some(break_duration) = self.break_duration {
            break_duration.write(writer)?;
        }
        writer.bits("unique_program_id", self.unique_program_identifier.into(), 16)?;
        writer.bits("avail_num", self.available_number.into(), 8)?;
        writer.bits("avails_expected", self.availables_expected.into(), 8)
    }
}
