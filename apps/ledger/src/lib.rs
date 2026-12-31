// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The asset ledger of the Tap: what happened to each recording, and the scrubber that reads the recordings again to find
//! audio that changed on the disk (WardBeckSystems/WBSps.ca-Site-building-tools#154). The crate wbs-asset-ledger does the
//! work; this one has the routes, the settings and the thread. All files are in the folder `asset-ledger` beside the log.
//!
//! ```text
//! GET  /api/ledger                    {state, head, missed, scrub: {running, error, run, outcomes, problem_count}}: no paths
//! GET  /api/ledger?entries=1          {lines: [{sequence, time, entry, previous, hash}], unreadable}, the newest first;
//!                                     &before=<sequence>, &limit= (50, at most 1000)
//! GET  /api/ledger?asset=<uuid>       the same, for one asset
//! GET  /api/ledger?verify=1           the check of the whole chain and of the notes: {intact, entries, problems, …}. It reads
//!                                     the whole ledger
//! GET  /api/ledger?settings=1         {scrub, interval_days, megabytes_per_second, folders, notes_folder}
//! GET  /api/ledger/scrub              the last report: {run, outcomes, problems: [{path, outcome, good_copies, …}]}
//! POST /api/ledger {"action": "scrub", "all"?: true}      a pass now; all: every file, also those that were read lately
//!                  {"action": "stop"}                     it goes on at the next pass
//!                  {"action": "note"}                     the latest hash goes to the notes folder now
//!                  {"action": "settings", …}              the keys above; a key that is not given stays
//! ```
//!
//! No route adds an entry: a page or a script cannot make one up. The programs of the Tap use the crate
//! (`wbs_asset_ledger::shared`): the catalogue for a registration, a change, a document that is given out and a deletion that a
//! person declares (apps/catalogue, trail.rs), the import for a file that came in or left the quarantine (apps/import), the
//! recording player and the delivery for audio that is given out, and the scrubber here.
//! 400: a wrong request. 409: another program holds the ledger. 503: the disk refuses.

mod plugin;
mod scrubbing;
mod settings;

pub use plugin::plug;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use settings::Settings;
use std::path::PathBuf;
use uuid::Uuid;
use wbs_asset_ledger::{note, read_notes, report, Error, Ledger, Report, Result};
use wbs_plugin::reply::query_value;

/// The most lines that one GET gives.
const MOST_LINES: usize = 1000;

/// Gives the folder of the ledger. Another crate of the Tap that records an entry uses the same one.
fn folder() -> PathBuf {
    wbs_asset_ledger::folder_of_the_tap()
}

/// Gives the one ledger of this program, which every part of the Tap writes into. Why one: it counts the entries that the disk
/// refused, and tells them in the next one.
fn ledger() -> &'static Ledger {
    wbs_asset_ledger::shared()
}

/// Gives the file in which the scrubber keeps what it knows.
fn state_file() -> PathBuf {
    folder().join("scrub.json")
}

fn refused(reason: impl Into<String>) -> Error {
    Error::Refused(reason.into())
}

/// Gives the state in short, with no path in it: every control protocol reads it.
fn status() -> Value {
    let read = || Ok::<_, Error>((ledger().chain.head()?, report(&state_file())?));
    let scrub = |last: Report| json!({"running": scrubbing::is_running(), "error": scrubbing::last_error(), "run": last.run.map(|run| json!({"number": run.number, "all": run.all, "started": run.started, "finished": run.finished, "resumed": run.resumed, "looked_at": run.looked_at, "bytes": run.bytes, "deleted": run.deleted, "unread": run.unread.len()})), "outcomes": last.outcomes, "problem_count": last.problems.len()});
    match read() {
        Ok((head, last)) => json!({"state": "ready", "head": head, "missed": ledger().chain.missed(), "scrub": scrub(last)}),
        Err(error) => json!({"state": "unavailable", "error": error.to_string(), "scrub": {"running": scrubbing::is_running(), "error": scrubbing::last_error()}}),
    }
}

/// Reads a whole number from the query. None: it is not there.
fn number<Number: std::str::FromStr>(query: &str, key: &str) -> Result<Option<Number>> {
    query_value(query, key).map(|text| text.trim().parse().map_err(|_| refused(format!("{key} is a whole number")))).transpose()
}

/// Gives lines of the ledger, of one asset or of all.
fn lines(query: &str, asset: Option<Uuid>) -> Result<Value> {
    let (before, limit) = (number(query, "before")?, number(query, "limit")?.unwrap_or(50).min(MOST_LINES));
    let found = match asset {
        Some(asset) => ledger().history(asset, before, limit),
        None => ledger().chain.read(before, limit, |_| true),
    }?;
    Ok(json!(found))
}

/// Checks the chain, with the notes when there is a folder for them. Notes that cannot be read are told, and the chain is still
/// checked.
fn verify() -> Result<Value> {
    let notes = settings::read()?.notes_folder.map_or(Ok(Vec::new()), |folder| read_notes(&folder));
    let (notes, trouble) = notes.map_or_else(|error| (Vec::new(), Some(error.to_string())), |notes| (notes, None));
    let mut answer = json!(ledger().chain.verify(&notes)?);
    answer["notes_error"] = json!(trouble);
    Ok(answer)
}

/// Answers GET /api/ledger.
fn read(query: &str) -> Result<Value> {
    let asked = |key: &str| query_value(query, key);
    if let Some(text) = asked("asset") {
        let asset = Uuid::parse_str(text.trim()).map_err(|_| refused("asset is the UUID (Universally Unique Identifier) of a recording"))?;
        lines(query, Some(asset))
    } else if asked("entries").is_some() {
        lines(query, None)
    } else if asked("verify").is_some() {
        verify()
    } else if asked("settings").is_some() {
        Ok(json!(settings::read()?))
    } else {
        Ok(status())
    }
}

/// Answers GET /api/ledger/scrub.
fn scrub_report() -> Result<Value> {
    let mut answer = json!(report(&state_file())?);
    answer["running"] = json!(scrubbing::is_running());
    answer["error"] = json!(scrubbing::last_error());
    Ok(answer)
}

/// The body of a POST, without the settings. A wrong name is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Scrub {
        #[serde(default)]
        all: bool,
    },
    Stop {},
    Note {},
}

/// Notes the latest hash in the folder of the settings. None: there is no folder, or no entry yet.
fn note_head(settings: &Settings) -> Result<Option<Value>> {
    match (&settings.notes_folder, ledger().chain.head()?) {
        (Some(notes_folder), Some(head)) => note(notes_folder, &head).map(|added| Some(json!({"head": head, "added": added}))),
        _ => Ok(None),
    }
}

/// Does POST /api/ledger.
fn post(mut fields: Map<String, Value>) -> Result<Value> {
    if fields.get("action") == Some(&json!("settings")) {
        fields.remove("action");
        let new = settings::change(fields)?;
        scrubbing::settings_changed(&new);
        return Ok(json!(new));
    }
    match serde_json::from_value(Value::Object(fields)).map_err(|error| refused(error.to_string()))? {
        Request::Scrub { all } => scrubbing::ask(all),
        Request::Stop {} => scrubbing::stop(),
        Request::Note {} => return note_head(&settings::read()?)?.ok_or_else(|| refused("there is no notes_folder in the settings, or no entry yet")),
    }
    Ok(json!({"done": true}))
}

#[cfg(test)]
mod tests;
