// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice commands of SCTE (Society of Cable Telecommunications Engineers) 35: splice_null, splice_schedule (schedule.rs), splice_insert and time_signal. A command of another type is kept as bytes.
//!
//! A presentation time (pts_time) is as sent; [`crate::SpliceInformationSection::effective_time`] gives the time to splice at.

use crate::bits::{Reader, Writer};
use crate::schedule::SpliceSchedule;
use crate::{DecodeError, Direction, EncodeError};

const SPLICE_NULL: u8 = 0x00;
const SPLICE_SCHEDULE: u8 = 0x04;
const SPLICE_INSERT: u8 = 0x05;
const TIME_SIGNAL: u8 = 0x06;
const BANDWIDTH_RESERVATION: u8 = 0x07;

/// What a section orders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpliceCommand {
    /// Nothing: a heartbeat, or a carrier of descriptors.
    SpliceNull,
    /// The breaks that will come, each with its time of day.
    SpliceSchedule(SpliceSchedule),
    SpliceInsert(SpliceInsert),
    /// A time that the descriptors beside it are about. `None`: now.
    TimeSignal { presentation_time: Option<u64> },
    /// Holds a place in the multiplex.
    BandwidthReservation,
    /// A command that this crate does not read (private_command 0xFF, or a new one).
    Other { command_type: u8, bytes: Vec<u8> },
}

/// One splice_insert: the start or the end of a break.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpliceInsert {
    pub event_identifier: u32,
    /// `None`: the event is cancelled.
    pub details: Option<SpliceInsertDetails>,
}

/// What a splice_insert that is not a cancellation says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpliceInsertDetails {
    pub direction: Direction,
    /// The event_id_compliance_flag as sent: false says that the event identifier follows section 9.9.3 of the standard
    /// (it names its source). Older senders always set this bit.
    pub event_identifier_compliance_flag: bool,
    pub point: SplicePoint,
    pub break_duration: Option<BreakDuration>,
    pub unique_program_identifier: u16,
    /// The number of this avail (a break that can be sold) in the programme. 0: not used.
    pub available_number: u8,
    pub availables_expected: u8,
}

/// Where a splice_insert splices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplicePoint {
    /// The whole programme, at this time. `None`: the sender gave no time.
    Program { presentation_time: Option<u64> },
    /// The whole programme, at the nearest opportunity.
    ProgramImmediate,
    /// Each listed elementary stream at its own time (deprecated by the standard).
    Components(Vec<ComponentSplice>),
    /// The elementary streams with these component tags, at the nearest opportunity (deprecated by the standard).
    ComponentsImmediate(Vec<u8>),
}

/// The splice of one elementary stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentSplice {
    pub component_tag: u8,
    /// `None`: the time of the first component in the list.
    pub presentation_time: Option<u64>,
}

/// The length of a break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BreakDuration {
    /// The splicer returns to the programme by itself when the duration is over.
    pub auto_return: bool,
    /// In ticks of the 90 kHz clock.
    pub duration: u64,
}

impl SpliceCommand {
    /// Gives the splice_command_type.
    pub fn command_type(&self) -> u8 {
        match self {
            SpliceCommand::SpliceNull => SPLICE_NULL,
            SpliceCommand::SpliceSchedule(_) => SPLICE_SCHEDULE,
            SpliceCommand::SpliceInsert(_) => SPLICE_INSERT,
            SpliceCommand::TimeSignal { .. } => TIME_SIGNAL,
            SpliceCommand::BandwidthReservation => BANDWIDTH_RESERVATION,
            SpliceCommand::Other { command_type, .. } => *command_type,
        }
    }

    /// Reads a command. `length` is `None` when the section does not give one: only a known command can then be read.
    pub(crate) fn read(command_type: u8, length: Option<usize>, reader: &mut Reader) -> Result<Self, DecodeError> {
        let Some(length) = length else {
            return Self::read_fields(command_type, reader)?.ok_or(DecodeError::UnknownCommandLength(command_type));
        };
        let bytes = reader.take("splice_command", length)?;
        let mut fields = Reader::new(bytes);
        let Some(command) = Self::read_fields(command_type, &mut fields)? else {
            return Ok(SpliceCommand::Other { command_type, bytes: bytes.to_vec() });
        };
        if fields.bytes_read() != length {
            return Err(DecodeError::CommandLength { command_type, length, read: fields.bytes_read() });
        }
        Ok(command)
    }

    /// Reads the fields of a known command. Gives `None` for any other.
    fn read_fields(command_type: u8, reader: &mut Reader) -> Result<Option<Self>, DecodeError> {
        Ok(Some(match command_type {
            SPLICE_NULL => SpliceCommand::SpliceNull,
            SPLICE_SCHEDULE => SpliceCommand::SpliceSchedule(SpliceSchedule::read(reader)?),
            SPLICE_INSERT => SpliceCommand::SpliceInsert(SpliceInsert::read(reader)?),
            TIME_SIGNAL => SpliceCommand::TimeSignal { presentation_time: read_time(reader)? },
            BANDWIDTH_RESERVATION => SpliceCommand::BandwidthReservation,
            _ => return Ok(None),
        }))
    }

    /// Gives the bytes of the command, without its type and length.
    pub(crate) fn to_bytes(&self) -> Result<Vec<u8>, EncodeError> {
        let mut writer = Writer::default();
        match self {
            SpliceCommand::SpliceNull | SpliceCommand::BandwidthReservation => {}
            SpliceCommand::SpliceSchedule(schedule) => schedule.write(&mut writer)?,
            SpliceCommand::SpliceInsert(insert) => insert.write(&mut writer)?,
            SpliceCommand::TimeSignal { presentation_time } => write_time(&mut writer, *presentation_time)?,
            SpliceCommand::Other { command_type: SPLICE_NULL | SPLICE_SCHEDULE | SPLICE_INSERT | TIME_SIGNAL | BANDWIDTH_RESERVATION, .. } => {
                return Err(EncodeError::KnownType(self.command_type()));
            }
            SpliceCommand::Other { bytes, .. } => writer.bytes(bytes),
        }
        Ok(writer.finish())
    }
}

impl SpliceInsert {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let event_identifier = reader.double_word("splice_event_id")?;
        let cancelled = reader.flag("splice_event_cancel_indicator")?;
        reader.bits("reserved", 7)?;
        let details = if cancelled { None } else { Some(SpliceInsertDetails::read(reader)?) };
        Ok(SpliceInsert { event_identifier, details })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("splice_event_id", self.event_identifier.into(), 32)?;
        writer.flag(self.details.is_none())?;
        writer.reserved(7)?;
        self.details.as_ref().map_or(Ok(()), |details| details.write(writer))
    }
}

impl SpliceInsertDetails {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let out_of_network = reader.flag("out_of_network_indicator")?;
        let whole_program = reader.flag("program_splice_flag")?;
        let has_duration = reader.flag("duration_flag")?;
        let immediate = reader.flag("splice_immediate_flag")?;
        let event_identifier_compliance_flag = reader.flag("event_id_compliance_flag")?;
        reader.bits("reserved", 3)?;
        Ok(SpliceInsertDetails {
            direction: if out_of_network { Direction::Out } else { Direction::In },
            event_identifier_compliance_flag,
            point: SplicePoint::read(reader, whole_program, immediate)?,
            break_duration: if has_duration { Some(BreakDuration::read(reader)?) } else { None },
            unique_program_identifier: reader.word("unique_program_id")?,
            available_number: reader.byte("avail_num")?,
            availables_expected: reader.byte("avails_expected")?,
        })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.flag(self.direction == Direction::Out)?;
        writer.flag(matches!(self.point, SplicePoint::Program { .. } | SplicePoint::ProgramImmediate))?;
        writer.flag(self.break_duration.is_some())?;
        writer.flag(matches!(self.point, SplicePoint::ProgramImmediate | SplicePoint::ComponentsImmediate(_)))?;
        writer.flag(self.event_identifier_compliance_flag)?;
        writer.reserved(3)?;
        self.point.write(writer)?;
        if let Some(break_duration) = self.break_duration {
            break_duration.write(writer)?;
        }
        writer.bits("unique_program_id", self.unique_program_identifier.into(), 16)?;
        writer.bits("avail_num", self.available_number.into(), 8)?;
        writer.bits("avails_expected", self.availables_expected.into(), 8)
    }
}

impl SplicePoint {
    fn read(reader: &mut Reader, whole_program: bool, immediate: bool) -> Result<Self, DecodeError> {
        if whole_program {
            return Ok(if immediate { SplicePoint::ProgramImmediate } else { SplicePoint::Program { presentation_time: read_time(reader)? } });
        }
        let count = reader.byte("component_count")?;
        if count == 0 {
            return Err(DecodeError::NoComponents);
        }
        if immediate {
            return Ok(SplicePoint::ComponentsImmediate(reader.take("component_tag", count.into())?.to_vec()));
        }
        let components = (0..count)
            .map(|_| Ok(ComponentSplice { component_tag: reader.byte("component_tag")?, presentation_time: read_time(reader)? }))
            .collect::<Result<_, DecodeError>>()?;
        Ok(SplicePoint::Components(components))
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        match self {
            SplicePoint::Program { presentation_time } => write_time(writer, *presentation_time),
            SplicePoint::ProgramImmediate => Ok(()),
            SplicePoint::Components(components) if components.is_empty() => Err(EncodeError::NoComponents),
            SplicePoint::ComponentsImmediate(tags) if tags.is_empty() => Err(EncodeError::NoComponents),
            SplicePoint::Components(components) => {
                writer.bits("component_count", components.len() as u64, 8)?;
                for component in components {
                    writer.bits("component_tag", component.component_tag.into(), 8)?;
                    write_time(writer, component.presentation_time)?;
                }
                Ok(())
            }
            SplicePoint::ComponentsImmediate(tags) => writer.counted("component_count", 8, tags),
        }
    }
}

impl BreakDuration {
    pub(crate) fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.flag(self.auto_return)?;
        writer.reserved(6)?;
        writer.bits("duration", self.duration, 33)
    }

    pub(crate) fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let auto_return = reader.flag("auto_return")?;
        reader.bits("reserved", 6)?;
        Ok(BreakDuration { auto_return, duration: reader.bits("duration", 33)? })
    }
}

/// Reads a splice_time.
fn read_time(reader: &mut Reader) -> Result<Option<u64>, DecodeError> {
    if reader.flag("time_specified_flag")? {
        reader.bits("reserved", 6)?;
        Ok(Some(reader.bits("pts_time", 33)?))
    } else {
        reader.bits("reserved", 7)?;
        Ok(None)
    }
}

/// Writes a splice_time.
fn write_time(writer: &mut Writer, presentation_time: Option<u64>) -> Result<(), EncodeError> {
    writer.flag(presentation_time.is_some())?;
    match presentation_time {
        Some(presentation_time) => {
            writer.reserved(6)?;
            writer.bits("pts_time", presentation_time, 33)
        }
        None => writer.reserved(7),
    }
}
