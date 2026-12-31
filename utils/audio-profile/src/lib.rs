// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loudness and quality control profile of one finished recording
//! (WardBeckSystems/WBSps.ca-Site-building-tools#146).
//!
//! ```text
//!   file ► wave.rs ► 10 millisecond grains ► channel.rs   each channel: peaks, clipping, DC offset, presence, blocks.rs
//!            │                             ├► loudness.rs  the programme: sliding windows and gates
//!            └► SHA-256 of the audio       └► pair.rs, silence.rs
//!                                      measure.rs ► report.rs (the profile) ► target.rs (pass, warn, fail)
//! ```
//!
//! - It opens the file for reading only. It never runs on the audio thread: `queue.rs` has one thread at the lowest
//!   priority, and one job runs at a time on the computer.
//! - A value that could not be measured says so and why (`Reading::NotMeasured`). It is never a zero.
//! - The K-weighting, the loudness formula and the true peak interpolator are those of the live meters
//!   (`wbs-fault-detectors`). The live meters have other time windows, so the windows and gates of a file are here.
//!
//! Standards: ITU-R BS.1770-4 (loudness, gates, true peak), EBU (European Broadcasting Union) Tech 3341 (time windows)
//! and Tech 3342 (loudness range).

mod audition;
mod blocks;
mod channel;
mod layout;
mod loudness;
mod measure;
mod pair;
mod priority;
mod queue;
mod report;
mod silence;
mod store;
mod target;
pub mod wave;

pub use layout::Layout;
pub use measure::{profile_file, profile_file_unless_stopped, Options};
pub use priority::lower_this_thread;
pub use queue::{profile_file_alone, profile_file_in_turns, Finished, ProfileQueue, Step};
pub use report::{ChannelProfile, Event, FileFacts, Profile, Reading, Stretch, Tool};
pub use store::{profile_folder, read_profile, store_profile};
pub use target::{Judgement, LimitResult, Outcome, Target, Targets};

/// The name and version that each profile carries. Why: a result of an older engine can be found and made again.
pub const TOOL_NAME: &str = "wbs-audio-profile";
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The version of the measuring itself. Raise it with each change that can change a reading.
pub const ENGINE_VERSION: u32 = 1;
/// The standards that the readings follow.
pub const STANDARDS: [&str; 3] = ["ITU-R BS.1770-4", "EBU Tech 3341", "EBU Tech 3342"];

/// Decibels of a linear magnitude. Minus infinity for zero.
pub(crate) fn decibels(magnitude: f64) -> f64 {
    20.0 * magnitude.log10()
}
