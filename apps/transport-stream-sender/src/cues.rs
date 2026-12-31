// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 in the programme that is sent
//! ([tools issue 199](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/199)).
//!
//! **Passed on:** the picture of the outside encoder gets new times on its way, so each cue of that encoder gets the same
//! change. Only its pts_adjustment is changed: all other bytes stay, so cues that this program cannot read pass too. A cue
//! keeps its place between the pictures: it goes out when the clock of the stream is where the clock of the encoder was
//! when the cue came. So the warning time before the splice stays the same, when the delay of the output is at least as long
//! as the encoder sends its pictures ahead of their time; else it gets shorter by the difference.
//!
//! **Inserted:** one cue for each request, never by itself.

use std::collections::VecDeque;

use wbs_scte35::{add_to_time_adjustment, SpliceInformationSection, TIME_MASK};
use wbs_transport_stream::{signed_ticks, Cue, Multiplexer, Program};
use wbs_transport_stream_receiver::cues::CueHistory;

use crate::insertion::{Insertion, When};

/// The packet identifier of the cues that are sent.
pub const CUE_PACKET_IDENTIFIER: u16 = 0x300;
/// A cue whose clock is farther than this from the pictures waits for the next picture (3 seconds: the 2 seconds after
/// which the pictures get a new time, and 1 second in the buffer of a decoder). Why: the clock of the encoder has jumped,
/// and only the next picture tells the new difference.
const FARTHEST_FROM_PICTURES: u64 = 3 * 90_000;
/// A cue does not wait longer than this for a picture that fits, 90 kilohertz ticks. Then the next picture gives it its
/// time, whatever the clock says; with no picture for one more second it is dropped.
const LONGEST_HOLD: u64 = 3 * 90_000;
/// The most cues that wait for a picture.
const MOST_HELD: usize = 64;
/// SCTE 35, section 9.9.2.1: the first cue of a break comes at least this long before it, 90 kilohertz ticks.
const SHORTEST_WARNING: u64 = 4 * 90_000;

/// What the pictures of the outside encoder are given now.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// what is added to their times (33 bits); `None` before the first picture
    pub shift: Option<u64>,
    /// the time of a picture that comes now, on the stream clock (not cut to 33 bits)
    pub wanted: u64,
}

/// The cues on their way through the output.
pub struct CuePass {
    program_number: u16,
    /// the programme tables announce the cues
    announced: bool,
    /// (the stream clock at its arrival, the cue): these wait for a picture
    held: VecDeque<(u64, Cue)>,
    history: CueHistory,
    passed: u64,
    inserted: u64,
    dropped: u64,
}

impl CuePass {
    pub fn new(program_number: u16) -> Self {
        Self { program_number, announced: false, held: VecDeque::new(), history: CueHistory::default(), passed: 0, inserted: 0, dropped: 0 }
    }

    /// Puts the packet identifier of the cues in the programme tables, once.
    pub fn announce(&mut self, multiplexer: &mut Multiplexer) -> Result<(), String> {
        if !self.announced {
            multiplexer.add_cues(self.program_number, CUE_PACKET_IDENTIFIER)?;
            self.announced = true;
        }
        Ok(())
    }

    /// Announces the cues when the tables of the outside encoder do.
    pub fn follow(&mut self, programs: &[Program], multiplexer: &mut Multiplexer) {
        if !self.announced && picture_program(programs).is_some_and(|program| program.streams.iter().any(|stream| stream.cues)) {
            if let Err(error) = self.announce(multiplexer) {
                wbs_log::log_limited(wbs_log::Level::Warn, "transport-stream-output", "cues", std::time::Duration::from_secs(60), &format!("splice cues are not passed: {error}"));
            }
        }
    }

    /// Takes one cue of the outside encoder.
    pub fn take(&mut self, cue: Cue, programs: &[Program], timing: Timing, multiplexer: &mut Multiplexer) {
        let now = multiplexer.clock();
        if cue.contents.is_err() {
            return self.drop(cue, "it is damaged", now);
        }
        if !picture_program(programs).is_some_and(|program| cue.programs.contains(&program.number)) {
            return self.drop(cue, "it belongs to a programme whose picture is not passed", now);
        }
        match timing.shift {
            Some(shift) if self.held.is_empty() && is_near(&cue, shift, timing.wanted) => self.send(cue, shift, multiplexer),
            _ if self.held.len() >= MOST_HELD => self.drop(cue, "too many cues wait for a picture", now),
            _ => self.held.push_back((now, cue)),
        }
    }

    /// Sends the cues that waited and fit now, and ends the wait of those that waited too long. `picture_came`: it is
    /// called for a new picture.
    pub fn release(&mut self, timing: Timing, picture_came: bool, multiplexer: &mut Multiplexer) {
        let now = multiplexer.clock();
        while let Some((came, cue)) = self.held.pop_front() {
            let is_late = now > came + LONGEST_HOLD;
            match timing.shift {
                Some(shift) if is_near(&cue, shift, timing.wanted) || picture_came && is_late => self.send(cue, shift, multiplexer),
                _ if now > came + LONGEST_HOLD + 90_000 => self.drop(cue, "no picture came to give it a time", now),
                _ => {
                    self.held.push_front((came, cue));
                    break;
                }
            }
        }
    }

    /// Gives a cue its new time and its place in the stream.
    fn send(&mut self, cue: Cue, shift: u64, multiplexer: &mut Multiplexer) {
        let now = multiplexer.clock();
        // the clock of the stream that is the same moment as the arrival at the encoder
        let ahead = cue.stream_time.map_or(0, |time| signed_ticks(now, time.wrapping_add(shift)));
        let send_time = now.saturating_add_signed(ahead.max(0));
        let section = match add_to_time_adjustment(&cue.section, shift) {
            Ok(section) => section,
            Err(error) => return self.drop(cue, &error.to_string(), now),
        };
        match multiplexer.push_cue(CUE_PACKET_IDENTIFIER, send_time, &section) {
            Ok(()) => {
                self.passed += 1;
                self.history.add("passed", "", sent(self.program_number, send_time, section), seconds(now));
            }
            Err(error) => self.drop(cue, &format!("the output did not take it: {error:?}"), now),
        }
    }

    fn drop(&mut self, cue: Cue, reason: &str, now: u64) {
        self.dropped += 1;
        self.history.add("dropped", reason, cue, seconds(now));
    }

    /// Sends a cue that somebody asked for. Gives it as it went out, with a warning when a splicer may be too late.
    pub fn insert(&mut self, request: &Insertion, delay: u64, multiplexer: &mut Multiplexer) -> Result<serde_json::Value, String> {
        if !self.announced {
            return Err("the programme tables do not announce splice cues: set \"insert_cues\" first".into());
        }
        let now = multiplexer.clock();
        let wait = match request.when {
            When::After(milliseconds) => delay + milliseconds * 90,
            When::Immediate => 0,
        };
        let section = request.section(now + wait)?;
        multiplexer.push_cue(CUE_PACKET_IDENTIFIER, now, &section).map_err(|error| format!("the output did not take the cue: {error:?}"))?;
        let cue = sent(self.program_number, now, section);
        let mut reply = wbs_transport_stream_receiver::cues::describe(&cue);
        let is_late = request.leaves_the_programme() && request.when != When::Immediate && wait < SHORTEST_WARNING;
        reply["warning"] = if is_late { "less than 4 seconds before the splice: a splicer may miss it".into() } else { "".into() };
        self.inserted += 1;
        self.history.add("inserted", "", cue, seconds(now));
        Ok(reply)
    }

    /// Gives the new lines for the log.
    pub fn take_lines(&mut self) -> Vec<String> {
        self.history.take_lines()
    }

    /// The counts and the last cues, for GET.
    pub fn json(&self) -> serde_json::Value {
        let mut reply = self.history.json();
        for (name, count) in [("passed", self.passed), ("inserted", self.inserted), ("dropped", self.dropped)] {
            reply[name] = count.into();
        }
        reply["packet_identifier"] = self.announced.then_some(CUE_PACKET_IDENTIFIER).into();
        reply
    }
}

/// The programme of the outside encoder whose picture is passed on: the first one with a picture.
fn picture_program(programs: &[Program]) -> Option<&Program> {
    programs.iter().find(|program| program.streams.iter().any(|stream| matches!(stream.stream_type, 0x1b | 0x24)))
}

/// Do the clock of the cue and the times of the pictures belong together? `wanted` is the time of a picture that comes now.
fn is_near(cue: &Cue, shift: u64, wanted: u64) -> bool {
    cue.stream_time.is_none_or(|time| signed_ticks(wanted, time.wrapping_add(shift)).unsigned_abs() <= FARTHEST_FROM_PICTURES)
}

fn seconds(ticks: u64) -> f64 {
    ticks as f64 / 90_000.0
}

/// A cue as it goes out, for the list.
fn sent(program_number: u16, send_time: u64, section: Vec<u8>) -> Cue {
    let contents = SpliceInformationSection::decode(&section);
    Cue { packet_identifier: CUE_PACKET_IDENTIFIER, programs: vec![program_number], stream_time: Some(send_time & TIME_MASK), section, contents }
}

#[cfg(test)]
#[path = "cues_tests.rs"]
mod tests;
