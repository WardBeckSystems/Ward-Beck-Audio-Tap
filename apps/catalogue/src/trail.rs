// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the catalogue writes into the asset ledger (WardBeckSystems/WBSps.ca-Site-building-tools#154): a recording that is
//! registered, a value that is changed, a document that is given out, and a recording that a person deleted.
//!
//! | What happens | Entry |
//! |---|---|
//! | A finished recording is registered for the first time, or a known one got its checksum | `sealed` |
//! | A recording that is still written is registered | `made` |
//! | A file that names its source is registered: an export, or a repaired, FLAC or other copy | `exported`, or `copied` with the kind as `code` |
//! | A known asset is found at a place that the catalogue did not have | `copied`, `code` `place-registered` |
//! | An asset is registered by its UUID (Universally Unique Identifier) alone, or comes from a document of another catalogue | `made`, `code` `without-file` or `catalogue-import` |
//! | A value is added, changed or removed; a document is imported; a correction goes down; an export is archived | `changed`, `code` says which |
//! | The write-back queue wrote the metadata into an export file | `changed`, `code` `metadata-written` |
//! | The EBUCore document of an asset is given out, or its whole record with the export of the catalogue | `accessed` |
//! | A person says that the files of a purge candidate are deleted | `deleted` |
//!
//! - The ledger takes no name, no value and no path: an entry has the UUID, a code and the short hash of the place.
//! - **Who:** a call from outside the Tap is `person` through `catalogue`. A call from inside is `program`, with the name that the
//!   caller gave itself (`sprockets`), or `tap`.
//! - The catalogue is changed first. When the ledger then refuses the entry, the change stays, the log tells it, and the answer has
//!   `ledger_error`. Why: a full disk must not undo what a person did, and must not go unseen.
//! - The same document of the same asset is one entry in a minute, however often a page asks for it.

use crate::holds::{self, ledger};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::{Error, Registered, Result, Store};
use wbs_asset_ledger::{place_of, ActorKind, Entry, Event};
use wbs_common::guard::Caller;

/// The name of this program in the ledger, and the name of a caller inside the Tap that gave none.
const PROGRAM: &str = "catalogue";
const INSIDE: &str = "tap";
/// How long the same read of the same asset is one entry.
const ONE_READ: Duration = Duration::from_secs(60);
/// The most reads that are remembered.
const MOST_READS: usize = 10_000;

/// Gives who asked on `route`: a person through this program, or a program of the Tap by its name.
fn actor(route: &str) -> (ActorKind, String) {
    if wbs_plugin::caller::of(route) != Caller::Inside {
        return (ActorKind::Person, PROGRAM.into());
    }
    let name = wbs_plugin::rewindle::client().name;
    let is_word = !name.is_empty() && name.len() <= 64 && name.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    (ActorKind::Program, if is_word { name } else { INSIDE.into() })
}

/// Gives a text as a code of the ledger: small letters, digits and hyphens.
fn code_of(text: &str) -> String {
    text.chars().map(|letter| if letter.is_ascii_alphanumeric() { letter.to_ascii_lowercase() } else { '-' }).take(64).collect()
}

/// One entry that is to be written.
struct Note<'note> {
    event: Event,
    code: Option<String>,
    place: Option<&'note Path>,
    /// The asset as the catalogue gives it: its checksum and its source go into the entry.
    asset: Option<&'note Value>,
}

/// Writes the entry for who asked on `route`. An error is the reason why the ledger does not have it.
fn write(route: &str, uuid: &str, note: &Note) -> std::result::Result<(), String> {
    write_as(actor(route), uuid, note)
}

/// Writes the entry of this actor.
fn write_as((kind, program): (ActorKind, String), uuid: &str, note: &Note) -> std::result::Result<(), String> {
    let asset = Uuid::parse_str(uuid).map_err(|_| "the asset has no UUID".to_string())?;
    let text = |key: &str| note.asset.and_then(|asset| asset[key].as_str());
    let entry = Entry {
        code: note.code.clone(),
        place: note.place.map(place_of),
        audio_sha256: text("audio_sha256").map(str::to_ascii_lowercase),
        related: text("derived_from").and_then(|source| Uuid::parse_str(source).ok()),
        ..Entry::new(note.event, asset, kind, &program)
    };
    ledger().record(&entry).map(|_| ()).map_err(|error| error.to_string())
}

/// Writes the entry, and tells the log and the answer when the ledger does not take it.
fn write_told(route: &str, uuid: &str, note: &Note, answer: &mut Value) {
    if let Err(reason) = write(route, uuid, note) {
        wbs_log::warn("catalogue", &format!("the asset ledger did not take {:?} of {uuid}: {reason}", note.event));
        if answer.is_object() {
            answer["ledger_error"] = json!(reason);
        }
    }
}

/// Gives what a registration is in the ledger. None: the catalogue had all of it already.
fn event_of(told: &Registered, has_source: bool) -> Option<(Event, Option<String>)> {
    match (told.is_new_asset, has_source) {
        (true, true) if told.is_export => Some((Event::Exported, None)),
        (true, true) => Some((Event::Copied, Some(code_of(told.make.as_deref().unwrap_or("derived"))))),
        (true, false) if !told.is_sealed_now => Some((Event::Made, None)),
        _ if told.is_sealed_now => Some((Event::Sealed, None)),
        _ if told.is_new_place => Some((Event::Copied, Some("place-registered".into()))),
        _ => None,
    }
}

/// Writes what the registration of the file at `path` brought. `asset` is the answer of the catalogue.
pub fn registered(route: &str, asset: &mut Value, told: &Registered, path: &Path) {
    let Some((event, code)) = event_of(told, asset["derived_from"].is_string()) else { return };
    let uuid = asset["uuid"].as_str().unwrap_or_default().to_string();
    let kept = asset.clone();
    // The real path, as the catalogue has it: the scrubber makes its places from the same.
    let place = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    write_told(route, &uuid, &Note { event, code, place: Some(&place), asset: Some(&kept) }, asset);
}

/// Registers the file at `path`, and writes what was new.
pub fn register_file(route: &str, store: &Store, path: &Path) -> Result<Value> {
    let (mut asset, told) = store.register_file_told(path)?;
    registered(route, &mut asset, &told, path);
    Ok(asset)
}

/// Registers an asset with no file, and writes it when it is new.
pub fn register_asset(route: &str, store: &Store, uuid: &str) -> Result<Value> {
    let is_new = !store.has_asset(uuid)?;
    let mut asset = store.register_asset(uuid)?;
    if is_new {
        made(route, &mut asset, "without-file");
    }
    Ok(asset)
}

/// Writes that the catalogue has a new asset that no file brought.
fn made(route: &str, asset: &mut Value, code: &str) {
    let uuid = asset["uuid"].as_str().unwrap_or_default().to_string();
    write_told(route, &uuid, &Note { event: Event::Made, code: Some(code.into()), place: None, asset: None }, asset);
}

/// Writes a change of the asset of the answer. `code` says which.
pub fn changed(route: &str, answer: &mut Value, code: &str) {
    let uuid = answer["uuid"].as_str().or_else(|| answer["asset"]["uuid"].as_str()).unwrap_or_default().to_string();
    write_told(route, &uuid, &Note { event: Event::Changed, code: Some(code_of(code)), place: None, asset: None }, answer);
}

/// Writes a change of each of these assets, which a correction of `source` reached.
pub fn corrected(route: &str, answer: &mut Value, reached: &[String], code: &str) {
    for uuid in reached {
        write_told(route, uuid, &Note { event: Event::Changed, code: Some(code_of(code)), place: None, asset: None }, answer);
    }
}

/// Writes each asset that came with a document of another catalogue.
pub fn imported(route: &str, answer: &mut Value) {
    let added: Vec<String> = answer["added"].as_array().into_iter().flatten().filter_map(|uuid| uuid.as_str().map(String::from)).collect();
    for uuid in added {
        write_told(route, &uuid, &Note { event: Event::Made, code: Some("catalogue-import".into()), place: None, asset: None }, answer);
    }
}

/// Writes that the queue wrote the metadata into the export file at `path`.
pub fn written(path: &Path) {
    let Some(identity) = wbs_asset_address::identity_of(path) else { return };
    let note = Note { event: Event::Changed, code: Some("metadata-written".into()), place: Some(path), asset: None };
    if let Err(reason) = write_as((ActorKind::Program, PROGRAM.into()), identity.address.uuid(), &note) {
        wbs_log::warn("catalogue", &format!("the asset ledger did not take the write-back of {}: {reason}", identity.address.uuid()));
    }
}

/// Writes the recordings of a folder whose sidecars brought values.
pub fn filled(route: &str, answer: &mut Value) {
    let brought = |recording: &Value| recording["added"].as_u64().is_some_and(|added| added > 0).then(|| recording["path"].as_str().map(String::from)).flatten();
    let paths: Vec<String> = answer["recordings"].as_array().into_iter().flatten().filter_map(brought).collect();
    for path in paths {
        if let Some(identity) = wbs_asset_address::identity_of(Path::new(&path)) {
            write_told(route, identity.address.uuid(), &Note { event: Event::Changed, code: Some("imported-sidecar".into()), place: None, asset: None }, answer);
        }
    }
}

/// Tells whether this read is a new one: the same asset and code were not read by the same caller in the last minute.
fn is_new_read(key: (String, String, String)) -> bool {
    static READS: Mutex<Option<HashMap<(String, String, String), Instant>>> = Mutex::new(None);
    let mut reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
    let reads = reads.get_or_insert_default();
    if reads.len() >= MOST_READS {
        reads.retain(|_, read| read.elapsed() < ONE_READ);
    }
    if reads.len() >= MOST_READS {
        reads.clear();
    }
    let now = Instant::now();
    let before = reads.insert(key, now);
    before.is_none_or(|before| now.duration_since(before) >= ONE_READ)
}

/// Writes that the metadata of an asset was given out, as `code` says. A ledger that refuses is told in the log only: the read
/// is done.
pub fn accessed(route: &str, uuid: &str, code: &str) {
    let Ok(uuid) = Uuid::parse_str(uuid.trim()).map(|uuid| uuid.to_string()) else { return };
    let (_, program) = actor(route);
    if !is_new_read((uuid.clone(), code.into(), program)) {
        return;
    }
    if let Err(reason) = write(route, &uuid, &Note { event: Event::Accessed, code: Some(code_of(code)), place: None, asset: None }) {
        wbs_log::log_limited(wbs_log::Level::Warn, "catalogue", "ledger-read", Duration::from_secs(600), &format!("the asset ledger did not take a read of {uuid}: {reason}"));
    }
}

/// Writes that a person deleted the files of an asset: `{uuid, deleted, places}`. From then on the scrubber does not report them
/// as missing.
///
/// - No part of the Tap deletes a recording. A person does it, and says so here.
/// - The asset has to be a purge candidate, so the catalogue has who decided it and why. It must not be under a legal hold.
/// - Every place that the catalogue has for it must be without the file: a file that is still there is not deleted.
/// - The record of the asset stays in the catalogue: what was made from it still names it.
pub fn declare_deleted(route: &str, store: &Store, uuid: &str) -> Result<Value> {
    let life = store.life(uuid)?;
    let uuid = life["uuid"].as_str().unwrap_or_default().to_string();
    if life["state"] != json!(State::PurgeCandidate) {
        return Err(Error::Refused(format!("{uuid}: only a purge candidate is declared deleted; make it one first, with who and why (action state)")));
    }
    let may_go = holds::may_go(&uuid, None, None)?;
    if may_go["answers"][0]["may_go"] != json!(true) {
        return Err(Error::Refused(format!("{uuid}: {}", may_go["answers"][0]["reason"].as_str().unwrap_or("it is under a legal hold"))));
    }
    let (places, _) = store.places(&uuid)?;
    if let Some(there) = places.iter().find(|place| place.symlink_metadata().is_ok()) {
        return Err(Error::Conflict(format!("{}: the file is still there. Nothing here deletes a recording: delete it yourself, then say so", there.display())));
    }
    let mut answer = json!({"uuid": uuid, "deleted": true, "places": places});
    // Written as an error and not only told: without the entry the scrubber reports the files as missing.
    let note = Note { event: Event::Deleted, code: Some("declared-by-a-person".into()), place: None, asset: None };
    write(route, &uuid, &note).map_err(|reason| Error::Storage(format!("the asset ledger: {reason}")))?;
    answer["state"] = life["state"].clone();
    Ok(answer)
}

#[cfg(test)]
#[path = "trail_tests.rs"]
pub(crate) mod tests;
