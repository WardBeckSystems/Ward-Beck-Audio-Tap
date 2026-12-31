// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The gate checks: what sends an audio file to the quarantine before it can reach an edit
//! (WardBeckSystems/WBSps.ca-Site-building-tools#145). `Checks` is a `Gate` of utils/ingest, which reads the headers.
//!
//! - rate.rs: the sample rate. timecode.rs: the start time and the frame rate. clock.rs: the clock of the recorder.
//!   layout.rs: what each channel is. recorded_timecode.rs: the timecode that was recorded as sound on a track.
//! - A check compares what the file says with what else it says, or with `Limits`. What the file does not say is not a
//!   fault, with one exception: the layout of more than two channels.
//! - A fault sends the file to the quarantine. A warning stands in the record of a file that goes in.
//! - The audio is read only where a track is named as timecode. A clock that drifted without a word in the file, on a file
//!   with no such track, is not found.

mod clock;
mod fields;
mod layout;
mod rate;
mod recorded_timecode;
mod timecode;

#[cfg(test)]
mod tests;

use clock::Verdict;
use std::path::Path;
use wbs_ingest::{Gate, Headers, Record};

/// The values that a station can want otherwise. They are set in one place: `Limits::default`.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The sample rates that may come in, in hertz. Empty: any.
    pub sample_rates: Vec<u32>,
    /// The most that the clock of the recorder may be off the network time, in seconds.
    pub clock_offset_seconds: f64,
    /// Tells whether the network time of the recorder is looked at: a take that lost it on the way goes to the quarantine, and a
    /// take of a recorder that never had it gets a warning.
    pub needs_synchronized_clock: bool,
    /// The most channels that need no description. Why two: one is mono and two are stereo, as in the loudness profile.
    pub channels_without_layout: u16,
    /// Tells whether a track that is named as timecode is read, and a jump in it sends the file to the quarantine.
    pub reads_recorded_timecode: bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            sample_rates: vec![32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000],
            // half a frame at 25 frames per second
            clock_offset_seconds: 0.020,
            needs_synchronized_clock: true,
            channels_without_layout: 2,
            reads_recorded_timecode: true,
        }
    }
}

/// The checks with their limits.
#[derive(Clone, Debug, Default)]
pub struct Checks(pub Limits);

impl Checks {
    /// Gives each fault that the headers show, in words. Empty: the file may go in.
    pub fn faults(&self, headers: &Headers) -> Vec<String> {
        self.verdict(headers, None).faults
    }

    /// Gives what a person should know of the headers and what does not stop the file.
    pub fn warnings(&self, headers: &Headers) -> Vec<String> {
        self.verdict(headers, None).warnings
    }

    /// Does every check. `copy` is the file itself: with it the timecode that was recorded as sound is read too.
    fn verdict(&self, headers: &Headers, copy: Option<&Path>) -> Verdict {
        let mut verdict = Verdict::default();
        rate::check(headers, &self.0, &mut verdict.faults);
        timecode::check(headers, &mut verdict.faults);
        clock::check(headers, &self.0, &mut verdict);
        layout::check(headers, &self.0, &mut verdict.faults);
        if let Some(copy) = copy.filter(|_| self.0.reads_recorded_timecode) {
            recorded_timecode::check(headers, copy, &mut verdict);
        }
        verdict
    }
}

impl Gate for Checks {
    fn reasons(&self, record: &Record, copy: &Path) -> Vec<String> {
        self.verdict(&record.headers, Some(copy)).faults
    }

    /// Why the file is read a second time here: the trait asks for the two lists one after the other. Only a file with a track that
    /// is named as timecode is read at all.
    fn warnings(&self, record: &Record, copy: &Path) -> Vec<String> {
        self.verdict(&record.headers, Some(copy)).warnings
    }
}
