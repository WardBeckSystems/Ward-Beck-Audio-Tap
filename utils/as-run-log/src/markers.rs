// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cue markers of a recording in the asset catalogue, and the short log that the cart rack plays with them
//! (WardBeckSystems/WBSps.ca-Site-building-tools#165).
//!
//! The markers are values of the data type `parts` (`wbs_cue_markers::CueMarkers::to_parts`). `cart_log` puts a part of a
//! planned log into the form that the cart rack takes (`POST /api/carts {"log": …}`): the address of each recording, its
//! markers in samples, and how it follows the one before. Only a marker that a person set or accepted goes to the player:
//! what a tool or a file proposed starts nothing.

use crate::plan::Catalogue;
use serde::Serialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;
use wbs_broadcast_log::{BroadcastLog, Line, LineKind, Transition};
use wbs_cue_markers::{is_cue_marker, CueMarkers, Markers};

const DATA_TYPE: &str = "parts";
/// The most items that the cart rack takes in one log. Why: it decodes each file whole into memory.
pub const MOST_ITEMS: usize = 16;

/// Gives the markers that the catalogue has of `asset`. None: it has none.
pub fn markers_of(catalogue: &dyn Catalogue, asset: Uuid) -> Result<Option<CueMarkers>, String> {
    let parts = catalogue.entries(asset, DATA_TYPE)?;
    CueMarkers::from_parts(asset, parts.iter().map(|(_, part)| part)).map_err(|refusal| refusal.to_string())
}

/// Keeps `record` as the markers of its asset, in place of those that the catalogue had. Gives how many it keeps now.
pub fn keep_markers(catalogue: &dyn Catalogue, record: &CueMarkers) -> Result<usize, String> {
    let parts = record.to_parts().map_err(|refusal| refusal.to_string())?;
    // First the read: an asset that the catalogue does not know is refused before anything changes.
    let before = catalogue.entries(record.asset, DATA_TYPE)?;
    for (entry, _) in before.iter().filter(|(_, part)| is_cue_marker(part)) {
        catalogue.remove(record.asset, *entry)?;
    }
    for part in &parts {
        catalogue.add(record.asset, DATA_TYPE, part)?;
    }
    Ok(parts.len())
}

/// A line that plays a recording and is not in the log of the cart rack.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemLeftOut {
    pub position: u32,
    pub reason: String,
}

/// A part of a planned log, for the cart rack.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CartLog {
    /// `[{asset, title?, transition?, sample_rate?, markers?: {audio_start: 480, …}, position}]`
    pub items: Vec<Value>,
    /// The line at which the log ends, because it cannot be played.
    pub left_out: Vec<ItemLeftOut>,
    /// The markers that only a tool or a file proposed, and that were not sent: `{position, marker}`.
    pub proposals_not_used: Vec<Value>,
}

/// Gives the accepted markers as plain numbers, and the names of the others.
fn accepted(markers: &Markers) -> (Map<String, Value>, Vec<&'static str>) {
    let (mut numbers, mut proposals) = (Map::new(), Vec::new());
    for (name, marker) in markers.set() {
        if marker.is_accepted() {
            numbers.insert(name.to_string(), json!(marker.sample));
        } else {
            proposals.push(name);
        }
    }
    (numbers, proposals)
}

/// Gives the item of one line. The markers of the line itself come before those of the catalogue: they are for this
/// place only.
fn item_of(catalogue: &dyn Catalogue, line: &Line, asset: Uuid, log: &mut CartLog) -> Result<Value, String> {
    let kept = match &line.marker_overrides {
        Some(overrides) => Some((overrides.sample_rate, overrides.markers.clone())),
        None => markers_of(catalogue, asset)?.map(|record| (record.sample_rate, record.markers)),
    };
    let mut item = json!({"asset": format!("urn:uuid:{asset}"), "position": line.position});
    if let Some(title) = &line.title {
        item["title"] = json!(title);
    }
    if let Some(transition) = line.transition {
        item["transition"] = json!(transition);
    }
    if let Some((sample_rate, markers)) = kept {
        let (numbers, proposals) = accepted(&markers);
        log.proposals_not_used.extend(proposals.into_iter().map(|marker| json!({"position": line.position, "marker": marker})));
        if !numbers.is_empty() {
            item["sample_rate"] = json!(sample_rate);
            item["markers"] = Value::Object(numbers);
        }
    }
    Ok(item)
}

/// Gives the lines of `log` from the position `from` as the log of the cart rack: at most `count` items, and never more
/// than `MOST_ITEMS`. It stops in front of a line that waits for a person (`stop`), but for the first one, and at a line
/// that cannot be played, which is named in `left_out`.
pub fn cart_log(catalogue: &dyn Catalogue, log: &BroadcastLog, from: u32, count: usize) -> Result<CartLog, String> {
    log.check().map_err(|refusal| refusal.to_string())?;
    let mut answer = CartLog::default();
    let plays = |line: &&Line| matches!(line.kind, LineKind::Asset | LineKind::VoiceTrackPlace) && line.position >= from;
    for line in log.lines.iter().filter(plays) {
        if answer.items.len() >= count.min(MOST_ITEMS) || (line.transition == Some(Transition::Stop) && !answer.items.is_empty()) {
            break;
        }
        let item = match line.asset {
            Some(asset) => item_of(catalogue, line, asset, &mut answer),
            None => Err("no recording is found for it".to_string()),
        };
        match item {
            Ok(item) => answer.items.push(item),
            // The log ends here: the item after it must not follow the one before it.
            Err(reason) => {
                answer.left_out.push(ItemLeftOut { position: line.position, reason });
                break;
            }
        }
    }
    Ok(answer)
}
