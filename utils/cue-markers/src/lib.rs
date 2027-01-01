// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cue markers of a recording (WardBeckSystems/WBSps.ca-Site-building-tools#165): where it starts and ends, where a
//! voice begins and has ended, the hook, and where the next item starts.
//!
//! A position is a sample number from the first sample of the file, which is 0, at the sample rate of the file. Each
//! marker is optional: one that nobody set is absent, never guessed. Each says who or what set it, and whether a person
//! accepted it.
//!
//! This crate opens no file and plays nothing. The recording is named by its UUID (Universally Unique Identifier).
//! `parts.rs` gives the markers as the asset catalogue keeps them.

mod parts;
mod record;
mod written;

pub use parts::{is_cue_marker, PART_NAMESPACE, PART_TYPE};
pub use record::{CueMarkers, Marker, Markers, Setter, SetterKind};
pub use written::Refusal;

/// The version of the record that this crate writes, and the newest that it reads.
pub const SCHEMA_VERSION: u32 = 1;
/// The largest position, in samples. Why: a web page holds a number exactly only up to here.
pub const MOST_SAMPLES: u64 = (1 << 53) - 1;
/// The longest written record, in bytes.
pub const MOST_TEXT: usize = 1 << 20;
