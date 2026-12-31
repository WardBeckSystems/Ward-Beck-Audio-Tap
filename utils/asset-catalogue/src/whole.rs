// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The records of the catalogue as one JSON (JavaScript Object Notation) document, and such a document into a catalogue
//! (WardBeckSystems/WBSps.ca-Site-building-tools#143): any program can read what the catalogue knows, without SQLite and
//! without this program.
//!
//! - **It has everything of each asset**, also the rights and the names of people who did not agree to be named. So the caller
//!   decides who may ask for it: the route takes it for a privileged action. What may leave the Tap is the EBUCore document.
//! - **It is not a backup.** `LEFT_OUT` is in every document. The backup of the database is the copy that SQLite makes
//!   (WardBeckSystems/WBSps.ca-Site-building-tools#164).
//! - **An import adds and never changes.** An asset that the catalogue has already stays as it is, and is told. A value that the
//!   data type of today refuses is told, and the rest of the asset is kept.
//! - A document has at most `MOST_ASSETS` assets: a large catalogue is read in parts, `next` after `next`.

use crate::error::{refused, Error, Result};
use crate::exchange;
use crate::store::{asset, data_type_of, has_place, save, uuid_of, Source, Store};
use rusqlite::Transaction;
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// The kind and the version of the document.
pub const SCHEMA: &str = "wbs-asset-catalogue/1";
/// The assets of one document when the question does not say it, and the most.
const ASSETS: u32 = 200;
pub const MOST_ASSETS: u32 = 1000;
/// What the catalogue has and the document has not.
pub const LEFT_OUT: [&str; 7] = [
    "the history of the technical and the rights tier",
    "which entry of its origin an inherited entry is a copy of",
    "the version stacks",
    "the storage tiers and their moves",
    "the sidecar folders and the state of each sidecar",
    "the write-back queue",
    "what was heard of the music, and the sound category list",
];

/// Gives one asset as the document has it: the keys of the database only, and no number of an entry.
fn asset_of_document(transaction: &Transaction, uuid: &str) -> Result<Value> {
    let mut kept = asset(transaction, uuid)?;
    let files: Vec<Value> = kept["files"].as_array().into_iter().flatten().map(|file| json!({"path": file["path"], "seen_at": file["seen_at"], "profile": file["profile"]})).collect();
    kept["files"] = json!(files);
    for (_, list) in kept["entries"].as_object_mut().into_iter().flatten() {
        // What every asset has without anybody entering it has no number, and is not kept.
        let entered = list.as_array().into_iter().flatten().filter(|entry| !entry["entry_id"].is_null());
        *list = entered.map(|entry| json!({"value": entry["value"], "source": entry["source"], "changed_at": entry["changed_at"]})).collect();
    }
    Ok(kept)
}

/// One entry of the document.
#[derive(Deserialize)]
struct Entered {
    value: Value,
    source: Source,
    changed_at: Option<String>,
}

/// One file of an asset of the document.
#[derive(Deserialize)]
struct Placed {
    path: String,
    seen_at: Option<String>,
    profile: Option<String>,
}

/// One field of an asset that is inherited or local.
#[derive(Deserialize)]
struct Marked {
    data_type: String,
    kind: Option<String>,
    state: String,
    from: Option<String>,
}

/// One asset of the document. A key that this version does not know is passed over: a newer program wrote it.
#[derive(Deserialize)]
struct Described {
    uuid: String,
    role: String,
    #[serde(default)]
    revision: i64,
    audio_sha256: Option<String>,
    derived_from: Option<String>,
    registered_at: String,
    changed_at: String,
    archived_at: Option<String>,
    #[serde(default)]
    files: Vec<Placed>,
    #[serde(default)]
    entries: Map<String, Value>,
    #[serde(default)]
    inheritance: Vec<Marked>,
}

/// What an import did.
#[derive(Default)]
struct Done {
    added: Vec<String>,
    entries: u64,
    already_there: Vec<String>,
    not_kept: Vec<Value>,
}

impl Done {
    fn refuse(&mut self, uuid: &str, what: &str, reason: impl std::fmt::Display) {
        self.not_kept.push(json!({"uuid": uuid, "what": what, "reason": reason.to_string()}));
    }
}

/// Keeps one entry, or nothing of it. Why the savepoint: a value that is refused in the middle leaves no half row.
fn keep_entry(transaction: &Transaction, uuid: &str, name: &str, entered: &Value) -> Result<()> {
    let data_type = data_type_of(name)?;
    let entered = Entered::deserialize(entered).map_err(|error| Error::Refused(error.to_string()))?;
    transaction.execute_batch("SAVEPOINT entry_of_document")?;
    let kept = (|| {
        let value = (data_type.check)(&entered.value)?;
        let entry = save(transaction, uuid, data_type, &value, &entered.source, (None, None))?;
        if let Some(changed_at) = &entered.changed_at {
            transaction.execute("UPDATE entry SET changed_at = ?2 WHERE entry_id = ?1", (entry, changed_at))?;
        }
        Ok(())
    })();
    transaction.execute_batch(if kept.is_ok() { "RELEASE entry_of_document" } else { "ROLLBACK TO entry_of_document; RELEASE entry_of_document" })?;
    kept
}

/// Keeps the places of the files of an asset. A place that another asset has stays with that one.
fn keep_files(transaction: &Transaction, described: &Described, done: &mut Done) -> Result<()> {
    for file in &described.files {
        if has_place(transaction, &file.path)? {
            done.refuse(&described.uuid, "files", format!("{}: the catalogue has another asset at this place", file.path));
            continue;
        }
        let has_profile = |name: &String| transaction.query_row("SELECT count(*) FROM export_profile WHERE name = ?1", [name], |row| row.get::<_, i64>(0)).map(|count| count > 0);
        let profile = match &file.profile {
            Some(name) if has_profile(name)? => Some(name),
            Some(name) => {
                done.refuse(&described.uuid, "files", format!("{}: there is no export profile {name}, so nothing is written to the file", file.path));
                None
            }
            None => None,
        };
        transaction.execute("INSERT INTO asset_file (path, asset_uuid, seen_at, profile) VALUES (?1, ?2, coalesce(?3, ?4), ?5)", (&file.path, &described.uuid, &file.seen_at, &described.registered_at, profile))?;
    }
    Ok(())
}

/// Keeps which fields of an asset are inherited or local.
fn keep_inheritance(transaction: &Transaction, described: &Described, done: &mut Done) -> Result<()> {
    for marked in &described.inheritance {
        let is_inherited = marked.state == "inherited";
        if data_type_of(&marked.data_type).is_ok_and(|data_type| data_type.inherited.is_none()) || !(is_inherited || marked.state == "local") {
            done.refuse(&described.uuid, "inheritance", format!("{}: {} is not kept", marked.data_type, marked.state));
            continue;
        }
        let origin = marked.from.as_ref().filter(|_| is_inherited);
        transaction.execute("INSERT INTO inherited_field (asset_uuid, data_type, kind, state, origin_uuid) VALUES (?1, ?2, ?3, ?4, ?5)", (&described.uuid, &marked.data_type, marked.kind.as_deref().unwrap_or_default(), &marked.state, origin))?;
    }
    Ok(())
}

/// Keeps one asset of the document, when the catalogue does not have it.
fn keep_asset(transaction: &Transaction, described: &Described, done: &mut Done) -> Result<()> {
    if transaction.query_row("SELECT count(*) FROM asset WHERE uuid = ?1", [&described.uuid], |row| row.get::<_, i64>(0))? > 0 {
        done.already_there.push(described.uuid.clone());
        return Ok(());
    }
    if !["archived", "export"].contains(&described.role.as_str()) {
        return refused(format!("{}: role is archived or export", described.uuid));
    }
    let sql = "INSERT INTO asset (uuid, role, audio_sha256, source_uuid, archived_at, revision, registered_at, changed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
    transaction.execute(sql, (&described.uuid, &described.role, &described.audio_sha256, &described.derived_from, &described.archived_at, described.revision, &described.registered_at, &described.changed_at))?;
    done.added.push(described.uuid.clone());
    for (name, list) in &described.entries {
        for entered in list.as_array().into_iter().flatten() {
            match keep_entry(transaction, &described.uuid, name, entered) {
                Ok(()) => done.entries += 1,
                Err(Error::Refused(reason)) => done.refuse(&described.uuid, name, reason),
                Err(error) => return Err(error),
            }
        }
    }
    keep_files(transaction, described, done)?;
    keep_inheritance(transaction, described, done)?;
    crate::sidecar::queue_asset(transaction, &described.uuid)
}

/// Keeps the export profiles and the provider of the document that the catalogue does not have. Its own stay as they are.
fn keep_shared(transaction: &Transaction, document: &Value) -> Result<()> {
    for profile in document["profiles"].as_array().into_iter().flatten() {
        if let (Some(name), Some(data_types)) = (profile["name"].as_str(), profile["data_types"].as_array()) {
            transaction.execute("INSERT INTO export_profile (name, data_types) VALUES (?1, ?2) ON CONFLICT DO NOTHING", (name, json!(data_types).to_string()))?;
        }
    }
    if !document["provider"].is_null() && exchange::provider(transaction)?.is_none() {
        transaction.execute("INSERT INTO metadata_provider VALUES (1, ?1)", [document["provider"].to_string()])?;
    }
    Ok(())
}

impl Store {
    /// Gives the records of the catalogue as a document: `{schema, exported_at, count, offset, next, provider, profiles, left_out,
    /// assets: [{uuid, role, revision, audio_sha256, derived_from, registered_at, changed_at, archived_at, files: [{path, seen_at,
    /// profile}], entries: {<data type>: [{value, source, changed_at}]}, inheritance}]}`, in the order of the UUIDs (Universally
    /// Unique Identifiers). `next` is the offset of the next part, or null at the end. `limit` 0: the usual number.
    pub fn export_whole(&self, offset: u32, limit: u32) -> Result<Value> {
        let limit = if limit == 0 { ASSETS } else { limit.min(MOST_ASSETS) };
        self.read(|transaction| {
            let count: u32 = transaction.query_row("SELECT count(*) FROM asset", [], |row| row.get(0))?;
            let mut statement = transaction.prepare("SELECT uuid FROM asset ORDER BY uuid LIMIT ?1 OFFSET ?2")?;
            let uuids: Vec<String> = statement.query_map((limit, offset), |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            let assets = uuids.iter().map(|uuid| asset_of_document(transaction, uuid)).collect::<Result<Vec<Value>>>()?;
            let exported_at: String = transaction.query_row(&format!("SELECT {}", crate::store::NOW), [], |row| row.get(0))?;
            let end = offset.saturating_add(assets.len() as u32);
            let mut statement = transaction.prepare("SELECT name, data_types FROM export_profile ORDER BY name")?;
            let profiles = statement.query_map([], |row| Ok(json!({"name": row.get::<_, String>(0)?, "data_types": serde_json::from_str::<Value>(&row.get::<_, String>(1)?).unwrap_or_default()})))?;
            Ok(json!({
                "schema": SCHEMA, "exported_at": exported_at, "count": count, "offset": offset, "next": (end < count && !assets.is_empty()).then_some(end),
                "provider": exchange::provider(transaction)?, "profiles": profiles.collect::<rusqlite::Result<Vec<Value>>>()?, "left_out": LEFT_OUT, "assets": assets,
            }))
        })
    }

    /// Puts the assets of a document of `export_whole` into the catalogue, in one transaction: `{assets, added, entries,
    /// already_there, not_kept: [{uuid, what, reason}]}`. An asset that is there already is not changed. The values keep the sources that the
    /// document names; no check of a tier is made, so the caller asks who may do this.
    pub fn import_whole(&self, document: &Value) -> Result<Value> {
        if document["schema"] != SCHEMA {
            return refused(format!("the document is not an export of the catalogue: schema is not {SCHEMA}"));
        }
        let Some(assets) = document["assets"].as_array() else { return refused("the document has no list of assets") };
        let read = |asset: &Value| {
            let described = Described::deserialize(asset).map_err(|error| Error::Refused(format!("an asset of the document: {error}")))?;
            Ok(Described { uuid: uuid_of(&described.uuid)?, ..described })
        };
        let described = assets.iter().map(read).collect::<Result<Vec<Described>>>()?;
        self.write(|transaction| {
            keep_shared(transaction, document)?;
            let mut done = Done::default();
            for asset in &described {
                keep_asset(transaction, asset, &mut done)?;
            }
            Ok(json!({"assets": done.added.len(), "added": done.added, "entries": done.entries, "already_there": done.already_there, "not_kept": done.not_kept}))
        })
    }
}

#[cfg(test)]
#[path = "whole_tests.rs"]
mod tests;
