// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of a day and its checks. `tests/records/version-1.json` is a full example.

use crate::clock_time::SECONDS_IN_A_DAY;
use crate::written::{Form, Refusal};
use crate::{ClockTime, MOST_LINES, MOST_TEXT, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use time::{format_description::well_known::Rfc3339, Date, Month, OffsetDateTime};
use uuid::Uuid;
use wbs_cue_markers::Markers;

const FORM: Form = Form { name: "wbs-broadcast-log", version: SCHEMA_VERSION, most_text: MOST_TEXT };

/// The log of one service for one broadcast day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BroadcastLog {
    /// The station or the channel.
    pub service: String,
    /// The day of the log, `YYYY-MM-DD`: the date on which the broadcast day starts.
    pub broadcast_date: String,
    /// The local time at which the broadcast day starts. An earlier time in the log is then after midnight, on the next
    /// date. None: nobody said it, and each time below 24:00:00 is taken on `broadcast_date`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_start: Option<ClockTime>,
    /// The name of the time zone, such as `America/Toronto`. It is kept for the program; no time is converted here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// The program that made the log, as told by the person who imports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_system: Option<String>,
    /// The name of the layout that the text was read with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Date, time and distance from UTC (Coordinated Universal Time), such as `2026-12-31T09:30:00-05:00`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_at: Option<String>,
    /// What is planned, in order.
    pub lines: Vec<Line>,
    /// What was aired. It never changes a planned line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub as_run: Vec<AsRun>,
    /// Fields that this version does not know. They are kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// One planned line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// Made when the line is made. The as-run results point at it.
    pub line_identifier: Uuid,
    /// The place in the order; the first is 1. The order rules, not the time.
    pub position: u32,
    pub kind: LineKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start: Option<ClockTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_rule: Option<StartRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_length_seconds: Option<u32>,
    /// The number of the item in the playout system. It is text: the zeros in front count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub house_number: Option<String>,
    /// The recording, when it was found; for a place of a voice track, the recording that fills it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<Uuid>,
    /// None: nobody looked for the recording yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
    /// Given back to the source untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_identifier: Option<String>,
    /// The code of an advertisement: ISCI (Industry Standard Coding Identification) or Ad-ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advertising_identifier: Option<String>,
    /// ISRC (International Standard Recording Code).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_code: Option<String>,
    /// For people. The title and the artist never find a recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker_overrides: Option<MarkerOverrides>,
    /// The number of the line in the source; the first is 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_line_number: Option<u32>,
    /// The line of the source, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_line: Option<String>,
    /// Why the line could not be read. Only for the kind `unknown`, which always has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// Markers for this place in the log only. They never change those of the recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkerOverrides {
    /// The rate that the positions count at: that of the recording.
    pub sample_rate: u32,
    pub markers: Markers,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Music,
    Traffic,
    Newsroom,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// A recording to play.
    Asset,
    /// The place of a break that the traffic system fills.
    TrafficBreak,
    /// A place that is held for a voice track.
    VoiceTrackPlace,
    /// Text for people.
    Note,
    /// An instruction to a playout system. It is kept and shown, never run.
    Command,
    /// A line that could not be read.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartRule {
    /// After the line before.
    Follow,
    /// At its scheduled start.
    AtTime,
}

/// How the line begins after the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    /// When the one before has finished.
    Play,
    /// At the segue marker of the one before.
    Segue,
    /// It waits for a person.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Resolved,
    NotFound,
    MoreThanOne,
}

/// What was aired, or was not. Each airing is one result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AsRun {
    /// The planned line. None: the item was not in the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_identifier: Option<Uuid>,
    /// The recording that was played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<Uuid>,
    pub status: AiredStatus,
    /// Date, time and distance from UTC, so that it is clear when the clocks change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// The length that was played, in samples at `sample_rate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_samples: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiredStatus {
    Completed,
    CutShort,
    NotPlayed,
}

/// A scheduled start on the calendar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalStart {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Below 24:00:00.
    pub time: ClockTime,
}

fn date_of(text: &str) -> Option<Date> {
    let bytes = text.as_bytes();
    let digits_and_dashes = bytes.len() == 10 && bytes.iter().enumerate().all(|(at, byte)| if at == 4 || at == 7 { *byte == b'-' } else { byte.is_ascii_digit() });
    if !digits_and_dashes {
        return None;
    }
    let month = Month::try_from(text[5..7].parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(text[..4].parse().ok()?, month, text[8..].parse().ok()?).ok()
}

fn date_text(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day())
}

fn is_time_with_distance(text: &str) -> bool {
    OffsetDateTime::parse(text, &Rfc3339).is_ok()
}

impl Line {
    pub fn new(line_identifier: Uuid, position: u32, kind: LineKind) -> Line {
        Line {
            line_identifier,
            position,
            kind,
            scheduled_start: None,
            start_rule: None,
            transition: None,
            scheduled_length_seconds: None,
            house_number: None,
            asset: None,
            resolution: None,
            return_identifier: None,
            event_identifier: None,
            advertising_identifier: None,
            recording_code: None,
            title: None,
            artist: None,
            marker_overrides: None,
            source_line_number: None,
            source_line: None,
            problem: None,
            other: BTreeMap::new(),
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.line_identifier.is_nil() {
            return Err("it has no identifier".into());
        }
        if (self.kind == LineKind::Unknown) != self.problem.is_some() {
            return Err("an unknown line, and only that, has a problem".into());
        }
        if self.source_line_number == Some(0) {
            return Err("the first line of a source is 1".into());
        }
        if self.start_rule == Some(StartRule::AtTime) && self.scheduled_start.is_none() {
            return Err("it starts at a time, and has no scheduled_start".into());
        }
        self.check_recording()
    }

    fn check_recording(&self) -> Result<(), String> {
        let plays = matches!(self.kind, LineKind::Asset | LineKind::VoiceTrackPlace);
        if !plays && (self.asset.is_some() || self.resolution.is_some() || self.marker_overrides.is_some()) {
            return Err("only an asset and a place for a voice track have a recording".into());
        }
        if self.asset.is_some_and(|asset| asset.is_nil()) {
            return Err("the identifier of its asset is empty".into());
        }
        if self.kind == LineKind::Asset && self.asset.is_none() && self.house_number.as_ref().is_none_or(|number| number.trim().is_empty()) {
            return Err("an asset has a house number or an identifier".into());
        }
        if self.asset.is_some() != (self.resolution == Some(Resolution::Resolved)) {
            return Err("a line that is resolved, and only that, has its asset".into());
        }
        match &self.marker_overrides {
            Some(overrides) if overrides.sample_rate == 0 => Err("its markers have no sample rate".into()),
            Some(overrides) => overrides.markers.check().map_err(|refusal| refusal.to_string()),
            None => Ok(()),
        }
    }
}

impl AsRun {
    fn check(&self, lines: &HashSet<Uuid>) -> Result<(), String> {
        match self.line_identifier {
            None if self.asset.is_none() => return Err("it names no line and no asset".into()),
            Some(line) if !lines.contains(&line) => return Err(format!("line {line} is not in the log")),
            _ => {}
        }
        if self.asset.is_some_and(|asset| asset.is_nil()) {
            return Err("the identifier of its asset is empty".into());
        }
        if self.played_samples.is_some() != self.sample_rate.is_some() || self.sample_rate == Some(0) {
            return Err("played_samples and sample_rate go together".into());
        }
        if self.played_samples.is_some_and(|samples| samples > wbs_cue_markers::MOST_SAMPLES) {
            return Err(format!("played_samples is at most {}", wbs_cue_markers::MOST_SAMPLES));
        }
        match (&self.started_at, self.status) {
            (None, AiredStatus::NotPlayed) if self.played_samples.is_none() => Ok(()),
            (_, AiredStatus::NotPlayed) => Err("it was not played, and has a start or a length".into()),
            (Some(start), _) if is_time_with_distance(start) => Ok(()),
            _ => Err("started_at is a date, a time and its distance from UTC".into()),
        }
    }
}

impl BroadcastLog {
    /// Makes a log with no lines.
    pub fn new(service: &str, broadcast_date: &str) -> BroadcastLog {
        BroadcastLog {
            service: service.into(),
            broadcast_date: broadcast_date.into(),
            day_start: None,
            time_zone: None,
            origin: None,
            source_system: None,
            source_layout: None,
            source_file: None,
            source_sha256: None,
            imported_at: None,
            lines: Vec::new(),
            as_run: Vec::new(),
            other: BTreeMap::new(),
        }
    }

    /// Reads a written record and checks it.
    pub fn read(text: &str) -> Result<BroadcastLog, Refusal> {
        let log: BroadcastLog = FORM.read(text)?;
        log.check()?;
        Ok(log)
    }

    pub fn write(&self) -> Result<String, Refusal> {
        self.check()?;
        FORM.write(self)
    }

    pub fn check(&self) -> Result<(), Refusal> {
        self.check_header().map_err(Refusal::not_valid)?;
        if self.lines.len() > MOST_LINES || self.as_run.len() > MOST_LINES {
            return Err(Refusal::TooMany(format!("a log has at most {MOST_LINES} lines and as many results")));
        }
        let (mut identifiers, mut position_before) = (HashSet::with_capacity(self.lines.len()), 0);
        for line in &self.lines {
            let refuse = |why: String| Refusal::not_valid(format!("the line at position {}: {why}", line.position));
            line.check().map_err(refuse)?;
            if line.position <= position_before {
                return Err(refuse(format!("the positions go up from 1, and the one before is {position_before}")));
            }
            if !identifiers.insert(line.line_identifier) {
                return Err(refuse("another line has its identifier".into()));
            }
            position_before = line.position;
        }
        for (index, result) in self.as_run.iter().enumerate() {
            result.check(&identifiers).map_err(|why| Refusal::not_valid(format!("as-run result {}: {why}", index + 1)))?;
        }
        Ok(())
    }

    fn check_header(&self) -> Result<(), String> {
        if self.service.trim().is_empty() {
            return Err("a log names its service".into());
        }
        // The next date is needed for the lines after midnight.
        if date_of(&self.broadcast_date).and_then(Date::next_day).is_none() {
            return Err(format!("broadcast_date {:?} is not a date, YYYY-MM-DD", self.broadcast_date));
        }
        if self.day_start.is_some_and(|start| start.seconds() >= SECONDS_IN_A_DAY) {
            return Err("day_start is before 24:00:00".into());
        }
        if self.time_zone.as_ref().is_some_and(|zone| zone.is_empty() || !zone.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/_+-".contains(&byte))) {
            return Err("time_zone is a name such as America/Toronto".into());
        }
        if self.source_sha256.as_ref().is_some_and(|checksum| checksum.len() != 64 || !checksum.bytes().all(|digit| digit.is_ascii_hexdigit())) {
            return Err("source_sha256 is 64 hexadecimal digits".into());
        }
        if self.imported_at.as_ref().is_some_and(|time| !is_time_with_distance(time)) {
            return Err("imported_at is a date, a time and its distance from UTC".into());
        }
        Ok(())
    }

    /// Gives the seconds from the midnight that starts `broadcast_date`.
    fn seconds_from_midnight(&self, start: ClockTime) -> u32 {
        match self.day_start {
            Some(day_start) if start < day_start => start.seconds() + SECONDS_IN_A_DAY,
            _ => start.seconds(),
        }
    }

    /// Gives the date and the time of the scheduled start of a line, as the clocks of the station show them. On the two
    /// days when the clocks change, an hour is missing or comes twice: the order of the lines rules.
    pub fn local_start(&self, line: &Line) -> Option<LocalStart> {
        let seconds = self.seconds_from_midnight(line.scheduled_start?);
        let date = date_of(&self.broadcast_date)?;
        let date = if seconds < SECONDS_IN_A_DAY { date } else { date.next_day()? };
        Some(LocalStart { date: date_text(date), time: ClockTime::from_seconds(seconds % SECONDS_IN_A_DAY)? })
    }

    /// Gives the positions of the lines that are scheduled before a line in front of them. Without `day_start`, the first
    /// line after midnight is one. Nothing is moved: a person looks at it.
    pub fn starts_that_go_back(&self) -> Vec<u32> {
        let (mut latest, mut positions) = (0, Vec::new());
        for line in &self.lines {
            let Some(start) = line.scheduled_start.map(|start| self.seconds_from_midnight(start)) else { continue };
            if start < latest {
                positions.push(line.position);
            }
            latest = start;
        }
        positions
    }
}
