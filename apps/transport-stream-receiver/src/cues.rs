// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The splice cues of SCTE (Society of Cable Telecommunications Engineers) 35 as a person and a program read them: a
//! line for the log, and a list of the last ones for GET
//! ([tools issue 199](https://github.com/WardBeckSystems/WBSps.ca-Site-building-tools/issues/199)).
//!
//! The transport stream input lists what it receives; the output (apps/transport-stream-sender) lists what it sends.
//! A cue is often sent again some times before its splice: the same bytes again are counted on the first one. A
//! splice_null with nothing in it is a heartbeat: it is only counted.

use std::collections::VecDeque;

use serde_json::{json, Value};
use wbs_scte35::{segmentation_type_name, text, ClearBody, Direction, SegmentationDescriptor, SegmentationUpid, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert, SplicePoint};
use wbs_transport_stream::{signed_ticks, Cue};

/// The cues that stay in the list.
const MOST_ENTRIES: usize = 32;
/// The same bytes within this time are the same cue sent again, seconds. Why: a file that is played in a loop gives the
/// same bytes too, and that is a new cue.
const REPEAT_TIME: f64 = 10.0;
/// The most lines in the log in one second. Why: a broken sender must not fill the disk.
const MOST_LINES_IN_A_SECOND: u32 = 10;

/// One cue of the list.
struct Entry {
    /// what happened to it: "received", "passed", "inserted" or "dropped"
    event: &'static str,
    /// why it was dropped, or ""
    reason: String,
    cue: Cue,
    /// when it came, UTC (Coordinated Universal Time)
    time_of_day: String,
    /// when it was heard last, seconds
    heard: f64,
    /// the time of the stream when it was heard last
    heard_stream_time: Option<u64>,
    repeats: u32,
}

/// The last cues and the counts.
#[derive(Default)]
pub struct CueHistory {
    entries: VecDeque<Entry>,
    /// good cues, each repeat too
    pub cues: u64,
    /// cues that cannot be used
    pub damaged: u64,
    pub heartbeats: u64,
    /// lines for the log that nobody has taken yet
    lines: Vec<String>,
    /// the second of the last line, and the lines in it
    line_second: (u64, u32),
}

impl CueHistory {
    /// Takes one cue at `now` (seconds, monotonic).
    pub fn add(&mut self, event: &'static str, reason: &str, cue: Cue, now: f64) {
        match &cue.contents {
            Ok(section) if is_heartbeat(section) => {
                self.heartbeats += 1;
                return;
            }
            Ok(_) => self.cues += 1,
            Err(_) => self.damaged += 1,
        }
        if let Some(same) = self.entries.iter_mut().find(|entry| entry.event == event && entry.cue.section == cue.section && now - entry.heard < REPEAT_TIME && !went_back(entry.heard_stream_time, cue.stream_time)) {
            same.heard = now;
            same.heard_stream_time = cue.stream_time;
            same.repeats += 1;
            return;
        }
        self.write_line(event, reason, &cue, now);
        if self.entries.len() >= MOST_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry { event, reason: reason.into(), heard_stream_time: cue.stream_time, cue, time_of_day: wbs_log::timestamp(), heard: now, repeats: 0 });
    }

    fn write_line(&mut self, event: &str, reason: &str, cue: &Cue, now: f64) {
        let second = now.max(0.0) as u64;
        if self.line_second.0 != second {
            self.line_second = (second, 0);
        }
        self.line_second.1 += 1;
        if self.line_second.1 < MOST_LINES_IN_A_SECOND {
            self.lines.push(line(event, reason, cue));
        } else if self.line_second.1 == MOST_LINES_IN_A_SECOND {
            self.lines.push("too many splice cues: the others of this second are only counted".into());
        }
    }

    /// Gives the new lines for the log.
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// The counts and the list, the newest first. `last` is the newest one in a few words.
    pub fn json(&self) -> Value {
        json!({
            "cues": self.cues, "damaged": self.damaged, "heartbeats": self.heartbeats,
            "last": self.entries.back().map(|entry| summary(&entry.cue)).unwrap_or_default(),
            "recent": self.entries.iter().rev().map(|entry| {
                let mut described = describe(&entry.cue);
                described["event"] = json!(entry.event);
                described["reason"] = json!(entry.reason);
                described["time_of_day"] = json!(entry.time_of_day);
                described["repeats"] = json!(entry.repeats);
                described
            }).collect::<Vec<_>>(),
        })
    }
}

/// Did the clock of the stream go back from one cue to the next? Then the stream started again.
fn went_back(before: Option<u64>, after: Option<u64>) -> bool {
    before.zip(after).is_some_and(|(before, after)| signed_ticks(before, after) < 0)
}

/// Is this a splice_null (or a place holder) with no descriptor?
fn is_heartbeat(section: &SpliceInformationSection) -> bool {
    section.clear_body().is_some_and(|body| body.descriptors.is_empty() && matches!(body.command, SpliceCommand::SpliceNull | SpliceCommand::BandwidthReservation))
}

fn seconds(ticks: impl Into<i128>) -> f64 {
    ticks.into() as f64 / 90_000.0
}

/// A time of the stream as hours, minutes, seconds and thousandths.
pub fn clock_text(ticks: u64) -> String {
    let thousandths = ticks / 90;
    format!("{:02}:{:02}:{:02}.{:03}", thousandths / 3_600_000, thousandths / 60_000 % 60, thousandths / 1000 % 60, thousandths % 1000)
}

fn direction_text(direction: Option<Direction>) -> &'static str {
    match direction {
        Some(Direction::Out) => "out",
        Some(Direction::In) => "in",
        None => "",
    }
}

fn command_name(body: Option<&ClearBody>) -> String {
    match body.map(|body| &body.command) {
        None => "encrypted".into(),
        Some(SpliceCommand::SpliceNull) => "splice_null".into(),
        Some(SpliceCommand::SpliceSchedule(schedule)) => format!("splice_schedule of {}", schedule.events.len()),
        Some(SpliceCommand::SpliceInsert(_)) => "splice_insert".into(),
        Some(SpliceCommand::TimeSignal { .. }) => "time_signal".into(),
        Some(SpliceCommand::BandwidthReservation) => "bandwidth_reservation".into(),
        Some(SpliceCommand::Other { command_type, .. }) => format!("command {command_type:#04x}"),
    }
}

/// The unique programme identifier of a segment: its text when it is one, else hexadecimal.
fn identifier_text(identifier: &SegmentationUpid) -> String {
    match std::str::from_utf8(&identifier.bytes) {
        Ok(words) if words.bytes().all(|letter| (0x20..0x7f).contains(&letter)) => words.into(),
        _ => text::to_hexadecimal(&identifier.bytes),
    }
}

fn segment_json(segment: &SegmentationDescriptor) -> Value {
    let details = segment.details.as_ref();
    json!({
        "event_identifier": segment.event_identifier, "cancelled": details.is_none(), "direction": direction_text(segment.direction()),
        "type_identifier": details.map(|details| details.type_identifier),
        "type": details.map(|details| segmentation_type_name(details.type_identifier)),
        "duration_seconds": details.and_then(|details| details.duration).map(seconds),
        "unique_program_identifier": details.map(|details| identifier_text(&details.upid)),
        "segment_number": details.map(|details| details.segment_number), "segments_expected": details.map(|details| details.segments_expected),
    })
}

fn segments(body: &ClearBody) -> impl Iterator<Item = &SegmentationDescriptor> {
    body.descriptors.iter().filter_map(|descriptor| match descriptor {
        SpliceDescriptor::Segmentation(segment) => Some(segment),
        _ => None,
    })
}

fn splice_insert(body: &ClearBody) -> Option<&SpliceInsert> {
    match &body.command {
        SpliceCommand::SpliceInsert(insert) => Some(insert),
        _ => None,
    }
}

/// Everything about one cue. A damaged one tells what it seems to say, with the reason in `error`.
pub fn describe(cue: &Cue) -> Value {
    let seems = cue.contents.clone().or_else(|_| SpliceInformationSection::decode_ignoring_checksum(&cue.section)).ok();
    let body = seems.as_ref().and_then(|section| section.clear_body());
    let insert = body.and_then(splice_insert);
    let details = insert.and_then(|insert| insert.details.as_ref());
    let splice_time = seems.as_ref().and_then(|section| section.splice_time());
    let pause = details.and_then(|details| details.break_duration);
    json!({
        "packet_identifier": cue.packet_identifier, "programs": cue.programs,
        "summary": summary(cue), "error": cue.contents.as_ref().err().map(|error| error.to_string()).unwrap_or_default(),
        "stream_time": cue.stream_time, "stream_time_text": cue.stream_time.map(clock_text),
        "splice_time": splice_time, "splice_time_text": splice_time.map(clock_text),
        "seconds_to_splice": cue.stream_time.zip(splice_time).map(|(from, to)| seconds(signed_ticks(from, to))),
        "command": seems.as_ref().map(|_| command_name(body)),
        "event_identifier": insert.map(|insert| insert.event_identifier),
        "cancelled": insert.is_some_and(|insert| insert.details.is_none()),
        "direction": direction_text(details.map(|details| details.direction)),
        "immediate": details.is_some_and(|details| matches!(details.point, SplicePoint::ProgramImmediate | SplicePoint::ComponentsImmediate(_))),
        "break_seconds": pause.map(|pause| seconds(pause.duration)), "auto_return": pause.map(|pause| pause.auto_return),
        "segments": body.into_iter().flat_map(segments).map(segment_json).collect::<Vec<_>>(),
        "section": text::to_base64(&cue.section),
    })
}

/// One cue in a few words, for a small screen: "OUT 1207 30S", "PROVIDER ADVERTISEMENT START 12".
pub fn summary(cue: &Cue) -> String {
    let Ok(section) = &cue.contents else { return "DAMAGED".into() };
    let Some(body) = section.clear_body() else { return "ENCRYPTED".into() };
    let words = match splice_insert(body) {
        Some(SpliceInsert { event_identifier, details: None }) => format!("CANCEL {event_identifier}"),
        Some(SpliceInsert { event_identifier, details: Some(details) }) => {
            let pause = details.break_duration.map(|pause| format!(" {:.0}S", seconds(pause.duration))).unwrap_or_default();
            format!("{} {event_identifier}{pause}", direction_text(Some(details.direction)))
        }
        None => segments(body).next().map_or_else(|| command_name(Some(body)).replace('_', " "), segment_summary),
    };
    words.to_uppercase()
}

fn segment_summary(segment: &SegmentationDescriptor) -> String {
    match &segment.details {
        None => format!("CANCEL {}", segment.event_identifier),
        Some(details) => match segmentation_type_name(details.type_identifier) {
            "" => format!("SEGMENT {:#04X} {}", details.type_identifier, segment.event_identifier),
            name => format!("{name} {}", segment.event_identifier),
        },
    }
}

/// One cue as a line for the log.
fn line(event: &str, reason: &str, cue: &Cue) -> String {
    let described = describe(cue);
    let mut words = format!("splice cue {event}: PID (packet identifier) {}, ", cue.packet_identifier);
    words += &cue.stream_time.map_or("no stream time".into(), |time| format!("at {}", clock_text(time)));
    words += &format!(", {} [{}]", described["command"].as_str().unwrap_or("unreadable"), described["summary"].as_str().unwrap_or_default());
    if let Some(splice_time) = described["splice_time_text"].as_str() {
        words += &format!(", splice at {splice_time}");
    }
    if let Some(wait) = described["seconds_to_splice"].as_f64() {
        words += &format!(" (in {wait:.3} s)");
    }
    for problem in [described["error"].as_str().unwrap_or_default(), reason].into_iter().filter(|problem| !problem.is_empty()) {
        words += &format!(", {problem}");
    }
    words + &format!(", section {}", described["section"].as_str().unwrap_or_default())
}

#[cfg(test)]
#[path = "cues_tests.rs"]
mod tests;
