// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The as-run log of the Tap: what the players really played (WardBeckSystems/WBSps.ca-Site-building-tools#169). The crate
//! wbs-as-run-log does the work, and its writer runs in each process that has a player (host/src/main.rs); this one has the
//! routes and the settings. All files are in the folder `as-run-log` beside the log.
//!
//! ```text
//! GET  /api/as-run                    {state, head, missed, lost_notes}: lost_notes are those of the whole log
//! GET  /api/as-run?day=2026-12-31     {airings: [{airing, player, output, item, asset, status, started_at, …}], lost_notes, …}
//! GET  /api/as-run?entries=1          {lines: [{sequence, time, entry, previous, hash}], unreadable}, the newest first;
//!                                     &before=<sequence>, &limit= (50, at most 1000)
//! GET  /api/as-run?verify=1           the check of the whole chain and of the notes: {intact, entries, problems, …}
//! GET  /api/as-run?settings=1         {day_start, tolerance_seconds, outputs, notes_folder, house_number_scheme}
//! GET  /api/as-run?markers=<uuid>      {markers: {schema, asset, sample_rate, markers} | null}: the cue markers that the
//!                                     catalogue keeps of a recording (wbs-cue-markers)
//! POST /api/as-run {"action": "compare", "log": {…}, "outputs"?: […]}          a planned log (wbs-broadcast-log) beside what
//!                                     was played: {log, rows, not_planned, …}. outputs: else those declared for its service
//!                  {"action": "compare_text", "text", "layout", "service", "date", "outputs"?}
//!                                     the same with a text log; layout: rivendell-standard or rivendell-counterpoint
//!                  {"action": "resolve", "log": {…}}                 the recording of each line, by its house number:
//!                                     {log, lines_that_play, resolved, not_found, more_than_one, not_filled, unknown_lines, is_ready}
//!                  {"action": "resolve_text", "text", "layout", "service", "date"}   the same with a text log
//!                  {"action": "hand_over_plan", "log": {…}}          the resolved lines go to the data type `planning` of the
//!                                     catalogue, each one once: {added, there_already, not_taken}
//!                  {"action": "hand_over", "day": "2026-12-31"}     the airings go to the publication history of the catalogue
//!                  {"action": "markers", "record": {…}}              keeps the cue markers of a recording in the catalogue, in
//!                                     place of those that it had: {kept}
//!                  {"action": "cart_log", "log": {…}, "player": 0, "from"?: 1, "count"?: 16, "play"?: true}
//!                                     gives the lines from the position `from` to the cart rack as its log, with the markers
//!                                     that a person set or accepted: {items, left_out, proposals_not_used, carts}
//!                  {"action": "note"}                               the latest hash goes to the notes folder
//!                  {"action": "settings", …}                        the keys above; a key that is not given stays
//! ```
//!
//! No route adds an airing: a page or a script cannot make one up. 400: a wrong request. 409: another program holds the log.
//! 503: the disk refuses.

mod catalogue;
mod plugin;
mod settings;

pub use plugin::plug;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use settings::Settings;
use std::sync::{Mutex, OnceLock, PoisonError};
use uuid::Uuid;
use wbs_as_run_log::{cart_log, compare, day_of, folder, hand_over, hand_over_plan, keep_markers, markers_of, resolve, BroadcastDay, LocalTime, MOST_ITEMS};
use wbs_asset_catalogue::Store;
use wbs_asset_ledger::{note, read_notes, Chain, Error, Result};
use wbs_broadcast_log::{BroadcastLog, Encoding, Layout, RIVENDELL_COUNTERPOINT, RIVENDELL_STANDARD};
use wbs_cue_markers::CueMarkers;
use wbs_plugin::reply::query_value;

/// The most lines that one GET gives.
const MOST_LINES: usize = 1000;

fn chain() -> &'static Chain {
    static CHAIN: OnceLock<Chain> = OnceLock::new();
    CHAIN.get_or_init(|| Chain::new(&folder()))
}

fn refused(reason: impl ToString) -> Error {
    Error::Refused(reason.to_string())
}

/// Counts the lost notes of the whole log. It is read again only when the log has a new line.
fn lost_notes(newest: u64) -> Result<u64> {
    static COUNTED: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    let mut counted = COUNTED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, lost)) = counted.filter(|(line, _)| *line == newest) {
        return Ok(lost);
    }
    let found = chain().read(None, usize::MAX, |line| line.entry["event"] == "lost")?;
    let lost = found.lines.iter().filter_map(|line| line.entry["notes"].as_u64()).sum();
    *counted = Some((newest, lost));
    Ok(lost)
}

fn status() -> Value {
    let read = || {
        let head = chain().head()?;
        let lost = head.as_ref().map_or(Ok(0), |head| lost_notes(head.sequence))?;
        Ok::<_, Error>((head, lost))
    };
    match read() {
        Ok((head, lost)) => json!({"state": "ready", "head": head, "missed": chain().missed(), "lost_notes": lost}),
        Err(error) => json!({"state": "unavailable", "error": error.to_string()}),
    }
}

fn number<Number: std::str::FromStr>(query: &str, key: &str) -> Result<Option<Number>> {
    query_value(query, key).map(|text| text.trim().parse().map_err(|_| refused(format!("{key} is a whole number")))).transpose()
}

fn broadcast_day(date: &str, settings: &Settings) -> Result<BroadcastDay> {
    BroadcastDay::new(date.trim(), settings.day_start).ok_or_else(|| refused(format!("{date:?} is not a day such as 2026-12-31")))
}

/// Checks the chain, with the notes when there is a folder for them. Notes that cannot be read are told.
fn verify() -> Result<Value> {
    let notes = settings::read()?.notes_folder.map_or(Ok(Vec::new()), |folder| read_notes(&folder));
    let (notes, trouble) = notes.map_or_else(|error| (Vec::new(), Some(error.to_string())), |notes| (notes, None));
    let mut answer = json!(chain().verify(&notes)?);
    answer["notes_error"] = json!(trouble);
    Ok(answer)
}

/// Answers GET /api/as-run.
fn read(query: &str) -> Result<Value> {
    let asked = |key: &str| query_value(query, key);
    if let Some(date) = asked("day") {
        Ok(json!(day_of(chain(), &broadcast_day(&date, &settings::read()?)?)?))
    } else if asked("entries").is_some() {
        Ok(json!(chain().read(number(query, "before")?, number(query, "limit")?.unwrap_or(50).min(MOST_LINES), |_| true)?))
    } else if asked("verify").is_some() {
        verify()
    } else if asked("settings").is_some() {
        Ok(json!(settings::read()?))
    } else if let Some(asset) = asked("markers") {
        let asset = Uuid::parse_str(asset.trim()).map_err(|_| refused("markers is the UUID of a recording"))?;
        let written = |record: CueMarkers| record.write().map_err(refused).and_then(|text| serde_json::from_str::<Value>(&text).map_err(refused));
        Ok(json!({"markers": markers_of(&catalogue::Routes, asset).map_err(refused)?.map(written).transpose()?}))
    } else {
        Ok(status())
    }
}

/// A text log of a traffic or a music system.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextLog {
    text: String,
    /// The name of its layout. Nothing guesses it.
    layout: String,
    service: String,
    date: String,
    #[serde(default)]
    outputs: Option<Vec<String>>,
}

/// The body of a POST, without the settings. A wrong name is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Compare {
        log: Box<BroadcastLog>,
        #[serde(default)]
        outputs: Option<Vec<String>>,
    },
    HandOver {
        day: String,
    },
    Resolve {
        log: Box<BroadcastLog>,
    },
    HandOverPlan {
        log: Box<BroadcastLog>,
    },
    Markers {
        /// The written record of wbs-cue-markers, with its `schema`.
        record: Value,
    },
    CartLog {
        log: Box<BroadcastLog>,
        /// Which PL400 plays it; the first is 0.
        player: u64,
        #[serde(default)]
        from: Option<u32>,
        #[serde(default)]
        count: Option<usize>,
        #[serde(default)]
        play: bool,
    },
    Note {},
}

impl TextLog {
    /// Reads the text into a planned log.
    fn read(&self, settings: &Settings) -> Result<BroadcastLog> {
        let layout = match self.layout.as_str() {
            "rivendell-standard" => RIVENDELL_STANDARD,
            "rivendell-counterpoint" => RIVENDELL_COUNTERPOINT,
            other => return Err(refused(format!("{other:?} is no layout: rivendell-standard or rivendell-counterpoint"))),
        };
        let header = BroadcastLog { day_start: settings.day_start, ..BroadcastLog::new(&self.service, &self.date) };
        // The body of a request is UTF-8, so the page or the script has converted the file.
        Layout::read(layout).and_then(|layout| layout.read_log(self.text.as_bytes(), Encoding::Utf8, header, Uuid::now_v7)).map_err(refused)
    }
}

/// Compares `log` with what was played on `outputs`, or else on those that are declared for its service.
fn compare_log(log: BroadcastLog, outputs: Option<Vec<String>>, settings: &Settings) -> Result<Value> {
    let declared = || settings.outputs.iter().filter(|(_, outlet)| outlet.service == log.service).map(|(output, _)| output.clone()).collect();
    let outputs = outputs.unwrap_or_else(declared);
    if outputs.is_empty() {
        return Err(refused(format!("no output is declared for the service {:?}: give outputs, or set them in the settings", log.service)));
    }
    let now = LocalTime::of(wbs_as_run::time_now()).ok_or_else(|| refused("the clock of this computer is wrong"))?;
    compare(chain(), log, &outputs, settings.tolerance_seconds, now).map(|comparison| json!(comparison))
}

fn hand_over_day(date: &str, settings: &Settings) -> Result<Value> {
    let day = broadcast_day(date, settings)?;
    let played = day_of(chain(), &day)?;
    let path = wbs_log::log_path().with_file_name("catalogue.sqlite");
    // No catalogue is made here: without one, no recording is in it.
    if !path.is_file() {
        return Err(refused("there is no asset catalogue on this computer yet"));
    }
    let store = Store::open(&path).map_err(|error| Error::Storage(error.to_string()))?;
    let mut answer = json!(hand_over(&store, &played.airings, &day, &settings.outputs));
    answer["lost_notes"] = json!(played.lost_notes);
    Ok(answer)
}

/// Finds the recording of each line by its house number, in the asset catalogue.
fn resolve_log(log: BroadcastLog, settings: &Settings) -> Result<Value> {
    resolve(&catalogue::Routes, log, settings.house_number_scheme.as_deref()).map(|resolved| json!(resolved)).map_err(refused)
}

/// Hands the plan to the catalogue. The channel is the one that the outputs of the service declare, when they agree.
fn hand_over_plan_of(log: &BroadcastLog, settings: &Settings) -> Result<Value> {
    let mut channels: Vec<&String> = settings.outputs.values().filter(|outlet| outlet.service == log.service).filter_map(|outlet| outlet.channel.as_ref()).collect();
    channels.dedup();
    let channel = if channels.len() == 1 { Some(channels[0].as_str()) } else { None };
    hand_over_plan(&catalogue::Routes, log, channel).map(|handed_over| json!(handed_over)).map_err(refused)
}

/// Gives a part of the log to the cart rack, which loads it and, with `play`, starts it.
fn send_cart_log(log: &BroadcastLog, player: u64, from: Option<u32>, count: Option<usize>, play: bool) -> Result<Value> {
    let found = cart_log(&catalogue::Routes, log, from.unwrap_or(1), count.unwrap_or(MOST_ITEMS)).map_err(refused)?;
    if found.items.is_empty() {
        return Err(refused(format!("no line from there can be played: {}", json!(found.left_out))));
    }
    let body = json!({"log": {"player": player, "items": found.items, "play": play}});
    let carts = catalogue::answer_of("the cart rack", wbs_plugin::route_post("/api/carts", &body.to_string())).map_err(refused)?;
    let mut answer = json!(found);
    answer["carts"] = carts["log"].clone();
    Ok(answer)
}

/// Does POST /api/as-run.
fn post(mut fields: Map<String, Value>) -> Result<Value> {
    let action = fields.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
    if action == "settings" {
        fields.remove("action");
        return settings::change(fields).map(|settings| json!(settings));
    }
    let settings = settings::read()?;
    if action == "compare_text" || action == "resolve_text" {
        fields.remove("action");
        let text: TextLog = serde_json::from_value(Value::Object(fields)).map_err(refused)?;
        let log = text.read(&settings)?;
        return if action == "compare_text" { compare_log(log, text.outputs, &settings) } else { resolve_log(log, &settings) };
    }
    match serde_json::from_value(Value::Object(fields)).map_err(refused)? {
        Request::Compare { log, outputs } => compare_log(*log, outputs, &settings),
        Request::HandOver { day } => hand_over_day(&day, &settings),
        Request::Resolve { log } => resolve_log(*log, &settings),
        Request::HandOverPlan { log } => hand_over_plan_of(&log, &settings),
        Request::Markers { record } => {
            let record = CueMarkers::read(&record.to_string()).map_err(refused)?;
            keep_markers(&catalogue::Routes, &record).map(|kept| json!({"kept": kept})).map_err(refused)
        }
        Request::CartLog { log, player, from, count, play } => send_cart_log(&log, player, from, count, play),
        Request::Note {} => match (&settings.notes_folder, chain().head()?) {
            (Some(notes_folder), Some(head)) => note(notes_folder, &head).map(|added| json!({"head": head, "added": added})),
            _ => Err(refused("there is no notes_folder in the settings, or no entry yet")),
        },
    }
}

#[cfg(test)]
mod tests;
