// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A planned log beside what was played. It reads a log of `wbs_broadcast_log` and fills its `as_run`; it changes no planned
//! line.
//!
//! An airing belongs to a line when it is the same recording: by the UUID (Universally Unique Identifier) of the line, and for
//! a line without one by its house number, which must be exactly the name of the file without its ending. Never by the title.
//! What finds no partner stays visible, on both sides.

use crate::airing::{airings_in, Aired};
use crate::local_time::{BroadcastDay, LocalTime};
use crate::pairing::pairs;
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;
use wbs_asset_ledger::{Chain, Error, Result};
use wbs_broadcast_log::{AiredStatus, AsRun, BroadcastLog, Line, LineKind};

const SECONDS_IN_A_DAY: i64 = crate::local_time::SECONDS_IN_A_DAY;

/// What became of a planned line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Completed,
    CutShort,
    /// It was to be played and could not be, or there is no airing of it.
    NotPlayed,
    /// Its time, with the tolerance, is not over.
    NotYet,
}

/// A planned recording, and its airing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub position: u32,
    pub line_identifier: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub house_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `2027-01-01T00:30:00`, on the clock of the station.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<String>,
    pub state: RowState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airing: Option<Aired>,
    /// How much later than planned it started. Negative: earlier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_seconds: Option<f64>,
    /// How much longer than planned it was played. Negative: shorter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longer_seconds: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Comparison {
    /// The planned log with its `as_run` filled.
    pub log: BroadcastLog,
    pub rows: Vec<Row>,
    /// The airings that no line planned. One without a UUID is only here: `as_run` has no place for it.
    pub not_planned: Vec<Aired>,
    /// The lines that name no recording and could not be compared, because they could not be read.
    pub unknown_lines: Vec<u32>,
    /// The lines that are planned before one in front of them. Without `day_start`, the first one after midnight is.
    pub starts_that_go_back: Vec<u32>,
    pub lost_notes: u64,
    pub missed_entries: u64,
    pub unreadable: u64,
}

/// A planned line that plays a recording, with its start on the wall in milliseconds.
struct Planned<'log> {
    line: &'log Line,
    scheduled: Option<(String, i64)>,
    airing: Option<usize>,
}

/// Pairs the lines and the airings that have the same key and no partner yet.
fn join<Key: Ord>(planned: &mut [Planned], airings: &[Aired], is_taken: &mut [bool], tolerance: i64, line_key: impl Fn(&Line) -> Option<Key>, airing_key: impl Fn(&Aired) -> Option<Key>) -> Result<()> {
    let mut groups: BTreeMap<Key, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (place, plan) in planned.iter().enumerate().filter(|(_, plan)| plan.airing.is_none()) {
        if let Some(key) = line_key(plan.line) {
            groups.entry(key).or_default().0.push(place);
        }
    }
    for (place, airing) in airings.iter().enumerate().filter(|(place, _)| !is_taken[*place]) {
        if let Some((_, places)) = airing_key(airing).and_then(|key| groups.get_mut(&key)) {
            places.push(place);
        }
    }
    for (lines, places) in groups.into_values() {
        let times: Vec<Option<i64>> = lines.iter().map(|place| planned[*place].scheduled.as_ref().map(|(_, start)| *start)).collect();
        let starts: Vec<i64> = places.iter().map(|place| airings[*place].start).collect();
        let found = pairs(&times, &starts, tolerance).ok_or_else(|| Error::Refused("one item is planned and played too often to compare".into()))?;
        for (line, airing) in found {
            planned[lines[line]].airing = Some(places[airing]);
            is_taken[places[airing]] = true;
        }
    }
    Ok(())
}

/// Gives the result of an airing for the record.
fn result_of(airing: &Aired, line: Option<Uuid>) -> AsRun {
    let was_played = airing.status != AiredStatus::NotPlayed;
    let mut other = BTreeMap::from([("airing".to_string(), airing.airing.to_string().into()), ("output".into(), airing.output.clone().into()), ("item".into(), airing.item.clone().into())]);
    for (name, checksum) in [("audio_sha256", &airing.identity.audio_sha256), ("file_sha256", &airing.identity.file_sha256)] {
        if let Some(checksum) = checksum {
            other.insert(name.into(), checksum.clone().into());
        }
    }
    AsRun {
        line_identifier: line,
        asset: airing.identity.asset,
        status: airing.status,
        started_at: Some(airing.started_at.clone()).filter(|_| was_played),
        played_samples: airing.played_samples.filter(|_| was_played),
        sample_rate: airing.sample_rate.filter(|_| was_played),
        reason: airing.reason.clone(),
        other,
    }
}

fn seconds(milliseconds: i64) -> f64 {
    milliseconds as f64 / 1000.0
}

impl Planned<'_> {
    /// Gives the row, and the result for the record. `deadline`: when a line without a time must have been played.
    fn finish(&self, airings: &[Aired], tolerance: i64, now: i64, deadline: i64, lost_notes: u64) -> (Row, Option<AsRun>) {
        let line = self.line;
        let start = self.scheduled.as_ref().map(|(_, start)| *start);
        let airing = self.airing.map(|place| &airings[place]);
        let state = match airing.map(|airing| airing.status) {
            Some(AiredStatus::Completed) => RowState::Completed,
            Some(AiredStatus::CutShort) => RowState::CutShort,
            Some(AiredStatus::NotPlayed) => RowState::NotPlayed,
            None if start.map_or(deadline, |start| start + tolerance) >= now => RowState::NotYet,
            None => RowState::NotPlayed,
        };
        let played = airing.and_then(|airing| Some(airing.played_samples? as f64 / f64::from(airing.sample_rate?)));
        let row = Row {
            position: line.position,
            line_identifier: line.line_identifier,
            house_number: line.house_number.clone(),
            title: line.title.clone(),
            scheduled: self.scheduled.as_ref().map(|(text, _)| text.clone()),
            state,
            airing: airing.cloned(),
            late_seconds: airing.zip(start).map(|(airing, start)| seconds(airing.start - start)),
            longer_seconds: played.zip(line.scheduled_length_seconds).map(|(played, planned)| ((played - f64::from(planned)) * 1000.0).round() / 1000.0),
        };
        let result = match (airing, state) {
            (Some(airing), _) => Some(result_of(airing, Some(line.line_identifier))),
            (None, RowState::NotYet) => None,
            (None, _) => {
                let doubt = if lost_notes > 0 { format!("; {lost_notes} notes of the players were lost, so it may have been played") } else { String::new() };
                // No recording: none was played.
                Some(AsRun { line_identifier: Some(line.line_identifier), asset: None, status: AiredStatus::NotPlayed, started_at: None, played_samples: None, sample_rate: None, reason: Some(format!("no airing of it was found{doubt}")), other: BTreeMap::new() })
            }
        };
        (row, result)
    }
}

/// Puts `log` beside what `chain` says was played on `outputs`. An item belongs to a line when it started at most `tolerance`
/// seconds before or after its time. `now`: a line that is planned later is not called missing.
///
/// The times of the log are on the clock of this computer: a time zone in the log is not converted.
pub fn compare(chain: &Chain, mut log: BroadcastLog, outputs: &[String], tolerance: u32, now: LocalTime) -> Result<Comparison> {
    let refused = |reason: String| Error::Refused(reason);
    log.check().map_err(|refusal| refused(refusal.to_string()))?;
    if !log.as_run.is_empty() {
        return Err(refused("the log has results already: compare the planned one".into()));
    }
    if outputs.is_empty() {
        return Err(refused("say on which outputs the service is played".into()));
    }
    if i64::from(tolerance) > SECONDS_IN_A_DAY {
        return Err(refused("the tolerance is at most one day".into()));
    }
    let tolerance = i64::from(tolerance) * 1000;
    let day = BroadcastDay::new(&log.broadcast_date, log.day_start).ok_or_else(|| refused("broadcast_date is not a date".into()))?;
    let plays = |line: &&Line| line.kind == LineKind::Asset || (line.kind == LineKind::VoiceTrackPlace && line.asset.is_some());
    let scheduled = |line: &Line| {
        let start = log.local_start(line)?;
        Some((format!("{}T{}", start.date, start.time), BroadcastDay::on_the_wall(&start.date, start.time)?))
    };
    let mut planned: Vec<Planned> = log.lines.iter().filter(plays).map(|line| Planned { line, scheduled: scheduled(line), airing: None }).collect();
    // A log can go on after the end of its day.
    let mut hours = day.milliseconds();
    hours.end = planned.iter().filter_map(|plan| plan.scheduled.as_ref()).map(|(_, start)| start + 1000).fold(hours.end, i64::max);
    let mut found = airings_in(chain, hours.start - tolerance..hours.end + tolerance)?;
    found.airings.retain(|airing| outputs.contains(&airing.output));
    let airings = found.airings;

    let mut is_taken = vec![false; airings.len()];
    // What was played comes first: a failed try before it is not the airing of the line.
    for is_played in [true, false] {
        let is_wanted = |airing: &Aired| (airing.status != AiredStatus::NotPlayed) == is_played;
        join(&mut planned, &airings, &mut is_taken, tolerance, |line| line.asset, |airing| airing.identity.asset.filter(|_| is_wanted(airing)))?;
        let house_number = |line: &Line| line.house_number.clone().filter(|number| line.asset.is_none() && !number.is_empty());
        join(&mut planned, &airings, &mut is_taken, tolerance, house_number, |airing| Some(airing.file_stem().to_string()).filter(|_| is_wanted(airing)))?;
    }
    let (rows, results): (Vec<Row>, Vec<Option<AsRun>>) = planned.iter().map(|plan| plan.finish(&airings, tolerance, now.on_the_wall(), hours.end + tolerance, found.lost_notes)).unzip();
    // Outside the day, only what belongs to a line of it counts.
    let is_alone = |(airing, is_taken): &(&Aired, bool)| !is_taken && hours.contains(&airing.start);
    let not_planned: Vec<Aired> = airings.iter().zip(is_taken.iter().copied()).filter(is_alone).map(|(airing, _)| airing.clone()).collect();
    let more = not_planned.iter().filter(|airing| airing.identity.asset.is_some()).map(|airing| result_of(airing, None));
    let results: Vec<AsRun> = results.into_iter().flatten().chain(more).collect();
    let unknown_lines = log.lines.iter().filter(|line| line.kind == LineKind::Unknown).map(|line| line.position).collect();
    let starts_that_go_back = log.starts_that_go_back();
    log.as_run = results;
    log.check().map_err(|refusal| refused(refusal.to_string()))?;
    Ok(Comparison { log, rows, not_planned, unknown_lines, starts_that_go_back, lost_notes: found.lost_notes, missed_entries: found.missed_entries, unreadable: found.unreadable })
}
