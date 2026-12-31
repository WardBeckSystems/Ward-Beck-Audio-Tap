// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The planned log and the asset catalogue: which recording each line means, and the hand-over of the plan
//! (WardBeckSystems/WBSps.ca-Site-building-tools#166, #169, #188).
//!
//! - `resolve`: each line that plays a recording gets its asset by its house number, which must be all of an identifier of
//!   exactly one asset (#172). Never by the title. A line without a match stays in the log and is named.
//! - `hand_over_plan`: each resolved line goes to the data type `planning` of its asset, once. The catalogue can then put
//!   the plan of an asset beside what was published (`GET /api/catalogue?reconcile=`).
//!
//! This file knows no route and no database: the caller gives it the catalogue as a `Catalogue`.

use crate::local_time::distance_on_the_wall;
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;
use wbs_broadcast_log::{BroadcastLog, Line, LineKind, Resolution};

const DATA_TYPE: &str = "planning";

/// What this file asks of the asset catalogue. An error is the reason, for a person.
pub trait Catalogue {
    /// Gives the assets that have exactly this identifier. `scheme`: only identifiers of the scheme with this label.
    fn assets_with_identifier(&self, value: &str, scheme: Option<&str>) -> Result<Vec<Uuid>, String>;
    /// Gives the entries that the asset has of one data type: the number of each and its value. An error: the catalogue
    /// does not know the asset.
    fn entries(&self, asset: Uuid, data_type: &str) -> Result<Vec<(i64, Value)>, String>;
    /// Adds one value to the asset.
    fn add(&self, asset: Uuid, data_type: &str, value: &Value) -> Result<(), String>;
    /// Takes the entry with this number from the asset.
    fn remove(&self, asset: Uuid, entry: i64) -> Result<(), String>;
}

/// A planned log with the recording of each line, and the lines that have none.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Resolved {
    /// The log with `asset` and `resolution` filled. Nothing else is changed.
    pub log: BroadcastLog,
    /// How many lines play a recording.
    pub lines_that_play: u32,
    /// How many of them have their asset now.
    pub resolved: u32,
    /// The positions of the lines whose house number no asset has.
    pub not_found: Vec<u32>,
    /// The positions of the lines whose house number more than one asset has: a person decides.
    pub more_than_one: Vec<u32>,
    /// The positions of the places for a voice track that nothing fills yet.
    pub not_filled: Vec<u32>,
    /// The positions of the lines that could not be read.
    pub unknown_lines: Vec<u32>,
    /// True: every line that plays has exactly one asset, and every line was read.
    pub is_ready: bool,
}

fn plays(line: &Line) -> bool {
    matches!(line.kind, LineKind::Asset | LineKind::VoiceTrackPlace)
}

/// Finds the recording of each line of `log` that plays one. A line that has its asset keeps it. `scheme`: only house
/// numbers of the scheme with this label count; None: an identifier of any scheme.
pub fn resolve(catalogue: &dyn Catalogue, mut log: BroadcastLog, scheme: Option<&str>) -> Result<Resolved, String> {
    log.check().map_err(|refusal| refusal.to_string())?;
    let (mut lines_that_play, mut resolved) = (0, 0);
    let (mut not_found, mut more_than_one, mut not_filled) = (Vec::new(), Vec::new(), Vec::new());
    for line in log.lines.iter_mut().filter(|line| plays(line)) {
        lines_that_play += 1;
        if line.asset.is_some() {
            resolved += 1;
            continue;
        }
        let Some(house_number) = line.house_number.as_deref().filter(|number| !number.trim().is_empty()) else {
            not_filled.push(line.position);
            continue;
        };
        let assets = catalogue.assets_with_identifier(house_number, scheme)?;
        line.resolution = Some(match assets[..] {
            [] => Resolution::NotFound,
            [asset] => {
                line.asset = Some(asset);
                Resolution::Resolved
            }
            _ => Resolution::MoreThanOne,
        });
        match line.resolution {
            Some(Resolution::Resolved) => resolved += 1,
            Some(Resolution::NotFound) => not_found.push(line.position),
            _ => more_than_one.push(line.position),
        }
    }
    let unknown_lines: Vec<u32> = log.lines.iter().filter(|line| line.kind == LineKind::Unknown).map(|line| line.position).collect();
    log.check().map_err(|refusal| refusal.to_string())?;
    let is_ready = resolved == lines_that_play && unknown_lines.is_empty();
    Ok(Resolved { log, lines_that_play, resolved, not_found, more_than_one, not_filled, unknown_lines, is_ready })
}

/// A line of the plan that the catalogue did not take.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LineNotTaken {
    pub position: u32,
    pub line_identifier: Uuid,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PlanHandedOver {
    /// The identifiers of the lines that are in the catalogue now.
    pub added: Vec<Uuid>,
    /// These were there before: the same line, or the same service at the same time of the same day.
    pub there_already: u64,
    pub not_taken: Vec<LineNotTaken>,
}

/// Gives the planned publication of a line: the EBUCore (European Broadcasting Union metadata) event that the data type
/// `planning` keeps. The time is that on the clock of this computer, with its distance from UTC (Coordinated Universal
/// Time), as the as-run log writes its times: the two can then be compared.
fn planned_event(log: &BroadcastLog, line: &Line, channel: Option<&str>) -> Value {
    let mut event = json!({
        "event_id": format!("urn:uuid:{}", line.line_identifier),
        "date": log.broadcast_date,
        "schedule_date": log.broadcast_date,
        "service": {"name": log.service},
    });
    if let Some(start) = log.local_start(line) {
        event["time"] = json!(format!("{}{}", start.time, distance_on_the_wall(&start.date, start.time)));
        event["date"] = json!(start.date);
    }
    if let Some(seconds) = line.scheduled_length_seconds {
        event["duration"] = json!(format!("PT{seconds}S"));
    }
    if let Some(title) = line.title.as_deref().filter(|title| !title.trim().is_empty()) {
        event["name"] = json!(title);
    }
    if let Some(channel) = channel {
        event["channel"] = json!({"name": channel});
    }
    event
}

/// Tells whether `kept`, a planned event of the asset, is the event `new`: the same line, or the same service at the same
/// time of the same day. Why the second: a text log that is read again gets new identifiers for its lines.
fn is_same_event(kept: &Value, new: &Value) -> bool {
    let place = |event: &Value| (event["date"].clone(), event["time"].clone(), event["schedule_date"].clone(), event["service"]["name"].clone());
    kept["event_id"] == new["event_id"] || (new["time"].is_string() && place(kept) == place(new))
}

/// Hands each resolved line of `log` to the data type `planning` of its asset. `channel`: the channel of the service, when
/// somebody declared one.
pub fn hand_over_plan(catalogue: &dyn Catalogue, log: &BroadcastLog, channel: Option<&str>) -> Result<PlanHandedOver, String> {
    log.check().map_err(|refusal| refusal.to_string())?;
    let mut answer = PlanHandedOver::default();
    for line in log.lines.iter().filter(|line| plays(line)) {
        let add = |asset: Uuid| {
            let event = planned_event(log, line, channel);
            if catalogue.entries(asset, DATA_TYPE)?.iter().any(|(_, kept)| is_same_event(kept, &event)) {
                return Ok(false);
            }
            catalogue.add(asset, DATA_TYPE, &event).map(|()| true)
        };
        let result = match line.asset {
            Some(asset) => add(asset),
            None => Err("no recording is found for it: resolve the log first".to_string()),
        };
        match result {
            Ok(true) => answer.added.push(line.line_identifier),
            Ok(false) => answer.there_already += 1,
            Err(reason) => answer.not_taken.push(LineNotTaken { position: line.position, line_identifier: line.line_identifier, reason }),
        }
    }
    Ok(answer)
}
