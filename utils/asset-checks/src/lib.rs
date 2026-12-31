// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The gate checks: what sends an audio file to the quarantine before it can reach an edit
//! (WardBeckSystems/WBSps.ca-Site-building-tools#145). `Checks` is a `Gate` of utils/ingest, which reads the headers.
//!
//! - rate.rs: the sample rate. timecode.rs: the start time and the frame rate. clock.rs: the clock of the recorder.
//!   layout.rs: what each channel is.
//! - A check compares what the file says with what else it says, or with `Limits`. What the file does not say is not a
//!   fault, with one exception: the layout of more than two channels.
//! - Only the headers are looked at. A clock that drifted without a word in the file is not found.

mod clock;
mod fields;
mod layout;
mod rate;
mod timecode;

#[cfg(test)]
mod tests;

use std::path::Path;
use wbs_ingest::{Gate, Headers, Record};

/// The values that a station can want otherwise. They are set in one place: `Limits::default`.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The sample rates that may come in, in hertz. Empty: any.
    pub sample_rates: Vec<u32>,
    /// The most that the clock of the recorder may be off the network time, in seconds.
    pub clock_offset_seconds: f64,
    /// Tells whether a file goes to the quarantine when its recorder says that its clock followed no network time.
    pub needs_synchronized_clock: bool,
    /// The most channels that need no description. Why two: one is mono and two are stereo, as in the loudness profile.
    pub channels_without_layout: u16,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            sample_rates: vec![32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000],
            // half a frame at 25 frames per second
            clock_offset_seconds: 0.020,
            needs_synchronized_clock: true,
            channels_without_layout: 2,
        }
    }
}

/// The checks with their limits.
#[derive(Clone, Debug, Default)]
pub struct Checks(pub Limits);

impl Checks {
    /// Gives each fault, in words. Empty: the file may go in.
    pub fn faults(&self, headers: &Headers) -> Vec<String> {
        let mut faults = Vec::new();
        rate::check(headers, &self.0, &mut faults);
        timecode::check(headers, &mut faults);
        clock::check(headers, &self.0, &mut faults);
        layout::check(headers, &self.0, &mut faults);
        faults
    }
}

impl Gate for Checks {
    fn reasons(&self, record: &Record, _copy: &Path) -> Vec<String> {
        self.faults(&record.headers)
    }
}
