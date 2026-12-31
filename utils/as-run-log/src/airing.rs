// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The entries of one day, put together: one result for each airing.

use crate::entry::{Entry, EventKind, Identity};
use crate::local_time::{BroadcastDay, LocalTime};
use serde::Serialize;
use std::collections::HashMap;
use std::ops::Range;
use uuid::Uuid;
use wbs_asset_ledger::{Chain, Result};
use wbs_broadcast_log::AiredStatus;

/// What stands in place of the end of an airing that has none.
const NO_END: &str = "no end was recorded: it is still on air, or the program stopped without a word";
const THROUGH: &str = "it had played to its end at least once before that";

/// One airing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Aired {
    pub airing: Uuid,
    pub player: String,
    pub output: String,
    pub item: String,
    #[serde(flatten)]
    pub identity: Identity,
    pub status: AiredStatus,
    /// Local time with its distance from UTC (Coordinated Universal Time). For what was not played: when it was to be.
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub played_samples: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    /// True: it has a start and no end.
    pub is_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `started_at` on the clock on the wall, in milliseconds.
    #[serde(skip)]
    pub(crate) start: i64,
}

/// What the log has of a day.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Day {
    /// In the order of their starts.
    pub airings: Vec<Aired>,
    /// The notes of players that were lost in this time: as many starts or ends may be missing.
    pub lost_notes: u64,
    /// The entries that a program could not write.
    pub missed_entries: u64,
    /// The lines of the log that cannot be read.
    pub unreadable: u64,
}

impl Aired {
    /// Puts the entries of one airing together. The entry of the end says everything, so the start is only needed without one.
    fn of(entry: Entry, identified: Option<&Identity>) -> Option<Aired> {
        let started_at = entry.started_at?;
        let start = LocalTime::parse(&started_at)?.on_the_wall();
        let is_open = entry.event == EventKind::Started;
        let status = match entry.event {
            EventKind::Ended => AiredStatus::Completed,
            EventKind::Failed => AiredStatus::NotPlayed,
            _ if entry.played_through => AiredStatus::Completed,
            _ => AiredStatus::CutShort,
        };
        let reason = match entry.reason {
            Some(reason) if entry.played_through => Some(format!("{reason}; {THROUGH}")),
            None if is_open => Some(NO_END.into()),
            reason => reason,
        };
        let identity = if entry.identity.is_empty() { identified.cloned().unwrap_or_default() } else { entry.identity };
        Some(Aired {
            airing: entry.airing?,
            player: entry.player?,
            output: entry.output?,
            item: entry.item?,
            identity,
            status,
            started_at,
            ended_at: entry.ended_at,
            played_samples: entry.played_samples,
            sample_rate: entry.sample_rate,
            is_open,
            reason,
            start,
        })
    }

    /// Gives the name of the file without its folder and its ending: the house number in a library that names its files so.
    pub(crate) fn file_stem(&self) -> &str {
        let name = self.item.rsplit(['/', '\\']).next().unwrap_or_default();
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    }
}

/// Reads the airings that started in `day`.
pub fn day_of(chain: &Chain, day: &BroadcastDay) -> Result<Day> {
    airings_in(chain, day.milliseconds())
}

/// Reads the airings that started in `range`, in milliseconds on the clock on the wall.
pub(crate) fn airings_in(chain: &Chain, range: Range<i64>) -> Result<Day> {
    let wall = |text: &str| LocalTime::parse(text).map(LocalTime::on_the_wall);
    // A line has its time in UTC; on the wall it is that of the clock of this computer.
    let is_line_in = |text: &str| LocalTime::parse(text).and_then(LocalTime::here).is_some_and(|time| range.contains(&time.on_the_wall()));
    let found = chain.read(None, usize::MAX, |line| {
        let is_kind = |kind: &str| line.entry["event"] == kind;
        is_kind("identified") || (line.missed.is_some() || is_kind("lost")) && is_line_in(&line.time) || line.entry["started_at"].as_str().and_then(wall).is_some_and(|start| range.contains(&start))
    })?;
    let mut day = Day { unreadable: found.unreadable, ..Day::default() };
    let (mut entries, mut identified): (HashMap<Uuid, Entry>, HashMap<Uuid, Identity>) = Default::default();
    // The newest comes first, so the end of an airing is seen before its start.
    for line in found.lines {
        if let Some(missed) = line.missed.as_ref().filter(|_| is_line_in(&line.time)) {
            day.missed_entries += missed.count;
        }
        let Ok(entry) = serde_json::from_value::<Entry>(line.entry) else {
            day.unreadable += 1;
            continue;
        };
        match (entry.event, entry.airing) {
            (EventKind::Lost, _) => day.lost_notes += entry.notes.unwrap_or(0),
            (EventKind::Identified, Some(airing)) => {
                identified.entry(airing).or_insert(entry.identity);
            }
            (_, Some(airing)) if entry.started_at.as_deref().and_then(wall).is_some_and(|start| range.contains(&start)) => {
                entries.entry(airing).or_insert(entry);
            }
            _ => {}
        }
    }
    day.airings = entries.into_iter().filter_map(|(airing, entry)| Aired::of(entry, identified.get(&airing))).collect();
    day.airings.sort_by(|one, other| (one.start, one.airing).cmp(&(other.start, other.airing)));
    Ok(day)
}
