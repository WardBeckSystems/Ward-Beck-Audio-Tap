// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SCTE (Society of Cable Telecommunications Engineers) 35 splice cues: when a programme leaves for a break, when it
//! returns, and what each part of it is.
//!
//! - [`SpliceInformationSection`] reads and writes the splice_info_section of a transport stream: splice_null, splice_schedule,
//!   splice_insert, time_signal, and the avail, DTMF (dual-tone multi-frequency), segmentation, time and audio descriptors.
//! - [`hls`] reads and writes the cue tags of HLS (HTTP (HyperText Transfer Protocol) Live Streaming) playlists.
//! - [`translate`] makes SCTE 35 sections from an SCTE 104 message (feature `scte104`, on by default).
//! - [`text`] reads and writes sections as hexadecimal and base64.
//!
//! The input comes from a network, so no field is trusted: a malformed or truncated section gives a [`DecodeError`] and
//! never a panic. A command or descriptor that this crate does not know is kept as bytes. An encrypted section is told
//! as [`SectionBody::Encrypted`]; there is no decryption.
//!
//! The layout follows the text of ANSI/SCTE 35 2023r1. Times are ticks of the 90 kHz clock, 33 bits wide.

mod bits;
mod command;
mod descriptor;
mod error;
pub mod hls;
mod schedule;
mod section;
mod segmentation;
pub mod text;
mod time;
#[cfg(feature = "scte104")]
pub mod translate;

pub use command::{BreakDuration, ComponentSplice, SpliceCommand, SpliceInsert, SpliceInsertDetails, SplicePoint};
pub use descriptor::{AudioChannel, SpliceDescriptor, CUE_IDENTIFIER};
pub use error::{DecodeError, EncodeError};
pub use schedule::{ScheduledPoint, ScheduledSplice, ScheduledSpliceDetails, SpliceSchedule, SECONDS_FROM_1970_TO_1980};
pub use section::{add_to_time_adjustment, checksum, ClearBody, SectionBody, SpliceInformationSection, TABLE_IDENTIFIER};
pub use segmentation::{
    segmentation_type_name, DeliveryRestrictions, SegmentationComponent, SegmentationDescriptor, SegmentationDetails, SegmentationUpid,
    SubSegments,
};
pub use time::{add_ticks, duration_from_ticks, ticks_from_duration, Direction, TICKS_PER_SECOND, TIME_MASK};
