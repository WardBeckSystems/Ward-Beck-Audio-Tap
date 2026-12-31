// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The log of a service for one broadcast day (WardBeckSystems/WBSps.ca-Site-building-tools#166): what is planned, in
//! order, and room for what was aired. It is made to be shared by radio playout (#165), the newsroom (#167) and the
//! as-run log (#169).
//!
//! A line that could not be read is kept and shown, with its reason. A value that nobody gave is absent. The order of
//! the lines rules, not their times.
//!
//! [`Layout::read_log`] reads a text log with fixed columns, as schedulers write it.
//!
//! This crate opens no file, finds no recording and plays nothing. Lines and recordings are named by a UUID
//! (Universally Unique Identifier).

mod clock_time;
mod fixed_columns;
mod record;
mod written;

pub use clock_time::ClockTime;
pub use fixed_columns::{Column, Encoding, Field, Layout, Word, MOST_COLUMNS, MOST_SOURCE, RIVENDELL_COUNTERPOINT, RIVENDELL_STANDARD};
pub use record::{AiredStatus, AsRun, BroadcastLog, Line, LineKind, LocalStart, MarkerOverrides, Origin, Resolution, StartRule, Transition};
pub use written::Refusal;

/// The version of the record that this crate writes, and the newest that it reads.
pub const SCHEMA_VERSION: u32 = 1;
/// The most lines of one day, and the most results of it. A day has 86 400 seconds.
pub const MOST_LINES: usize = 20_000;
/// The longest written record, in bytes.
pub const MOST_TEXT: usize = 64 << 20;
