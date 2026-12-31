// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Virtual clips: a clip is a record of pointers into recordings, never a copy of their audio
//! (WardBeckSystems/WBSps.ca-Site-building-tools#160).
//!
//! 1. [`Clip::read`] and [`Clip::write`]: the record and its written form, JSON (JavaScript Object Notation).
//! 2. [`Plan::make`]: checks a clip, and each clip in it, against the real sources, and lays it out on one timeline.
//! 3. [`Renderer`]: makes the samples of a plan, block by block, with no memory allocation after it is made.
//!
//! The program gives the sources through one small interface, [`Sources`]. This crate opens no file, knows no path and
//! converts no sample rate: what does not fit is refused with a [`Refusal`] that says where and why.
//!
//! A recording is named by its UUID (Universally Unique Identifier). A frame is one sample of every track.

mod plan;
mod record;
mod refusal;
mod render;
mod sample;
mod shape;
mod sources;

pub use plan::{Plan, UsedAsset};
pub use record::{Clip, Fade, Piece, Source, SourceKind, SCHEMA_VERSION};
pub use refusal::{Reason, Refusal};
pub use render::{ReadProblem, Renderer};
pub use sample::{from_24_bits, to_24_bits, write_24_bits};
pub use shape::Shape;
pub use sources::{AssetFacts, ReadFailure, Samples, Sources};

/// The largest position or length, in samples. Why: a web page holds a number exactly only up to here.
pub const MOST_SAMPLES: u64 = (1 << 53) - 1;
/// The most tracks of a clip, and of a source.
pub const MOST_TRACKS: usize = 1024;
/// The most pieces of one clip.
pub const MOST_PIECES: usize = 20_000;
/// The longest written record, in bytes.
pub const MOST_TEXT: usize = 16 << 20;
/// The most levels of clips in clips, the outer one included.
pub const MOST_LEVELS: usize = 8;
/// The most pieces of a plan, with those of the nested clips. Why: a few small records that each hold the next one many
/// times would else fill the memory.
pub const MOST_PLANNED_PIECES: usize = 100_000;
/// The range of the gain of a piece, in decibels: that of an export of SPROCKETS.
pub const GAIN_RANGE: std::ops::RangeInclusive<f64> = -120.0..=40.0;
