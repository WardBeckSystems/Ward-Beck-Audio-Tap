// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The write-back queue: it puts the EBUCore document of an asset into its export files
//! (WardBeckSystems/WBSps.ca-Site-building-tools#140). An archived file is never written to. docs/METADATA-IN-FILES.md has the
//! rules for all metadata in and beside files.
//!
//! - A file is written to only when all of this is true: its asset is an export in the catalogue, the user gave the file
//!   an export profile, and the file itself says that it is this export (its UUID (Universally Unique Identifier), its
//!   source and its recipe). All of it is asked again just before the file is replaced.
//! - The export profile lists the data types that may go into a file. `review_note_markers` in it puts the review notes that are
//!   not done into the file as markers too (markers.rs), those of its sources at their places in it.
//! - An edit puts the file into the queue in its own transaction. Many edits give one write, of the newest state.
//! - The writer makes a new file beside the old one, checks its audio against the checksum, and renames it into place. So
//!   nobody ever sees half a file, and a hard link to the old file keeps the old bytes.
//! - A failure of the disk is tried again, later each time. A refusal is not.

use crate::ebucore::document;
use crate::entry::Tier;
use crate::error::{refused, Error, Result};
use crate::follow;
use crate::store::{data_type_of, role_of, Store, NOW};
use crate::wave::{disk_error, WaveFile};
use crate::sidecar;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a file is tried before it is `failed`.
pub(crate) const MOST_ATTEMPTS: u32 = 8;
/// The wait after the first failure, in seconds. Each next one is twice as long.
pub(crate) const FIRST_WAIT: i64 = 10;
/// A file that is `running` for so many seconds was left by a program that stopped, and is taken again.
const LEFT_BEHIND: i64 = 1800;
/// What an export profile has for the review notes as markers. It is no data type: the notes are in `text_lines`.
pub(crate) const NOTE_MARKERS: &str = "review_note_markers";
/// The end of the name of a new file until it takes the place of the old one.
const UNFINISHED: &str = "wbs-write-back";

/// What came of one file of the queue.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub path: PathBuf,
    /// `done`, `refused`, `failed`, or `queued` when it is tried again.
    pub state: &'static str,
    pub message: Option<String>,
}

/// One file that this worker took from the queue.
pub(crate) struct Job {
    path: String,
    asset: String,
    claim: String,
    attempts: u32,
    document: String,
    /// The markers as whole chunks. None: the profile does not have them.
    markers: Option<Vec<u8>>,
}

/// Puts the export files of an asset into the queue. A file with no profile is left alone. An archived asset gets its sidecar
/// written, where a person asked for one.
pub(crate) fn queue_asset(transaction: &Transaction, uuid: &str) -> Result<()> {
    sidecar::queue_asset(transaction, uuid)?;
    queue(transaction, "asset_uuid = ?1", uuid)
}

/// Puts the files that `condition` chooses into the queue.
fn queue(transaction: &Transaction, condition: &str, value: &str) -> Result<()> {
    let sql = format!(
        "INSERT INTO write_back (path, state, revision, due, changed_at)
         SELECT path, 'queued', revision, unixepoch(), {NOW} FROM asset_file JOIN asset ON uuid = asset_uuid
         WHERE {condition} AND role = 'export' AND profile IS NOT NULL
         ON CONFLICT (path) DO UPDATE SET state = 'queued', revision = excluded.revision, attempts = 0, claim = NULL, due = excluded.due, message = NULL, changed_at = excluded.changed_at"
    );
    transaction.execute(&sql, [value])?;
    Ok(())
}

/// Puts every file that has a profile into the queue. Why: something of every document changed.
pub(crate) fn queue_all(transaction: &Transaction) -> Result<()> {
    sidecar::queue_profile(transaction, None)?;
    queue(transaction, "profile <> ?1", "")
}

/// Checks that this worker still has the job, and that the asset may still be written.
pub(crate) fn check_claim(transaction: &Transaction, job: &Job) -> Result<()> {
    let sql = "SELECT role FROM write_back JOIN asset_file USING (path) JOIN asset ON uuid = asset_uuid WHERE path = ?1 AND state = 'running' AND claim = ?2";
    match transaction.query_row(sql, (&job.path, &job.claim), |row| row.get::<_, String>(0)).optional()?.as_deref() {
        Some("export") => crate::holds::check_write(transaction, &job.asset),
        Some(_) => refused("the asset is archived"),
        None => Err(Error::Conflict("the asset changed while the file was written; it is in the queue again".into())),
    }
}

/// Checks that the file at `path` may be written to for this asset.
fn check_file(path: &Path, asset: &str) -> Result<WaveFile> {
    let metadata = path.symlink_metadata().map_err(|error| disk_error(path, &error))?;
    if !metadata.is_file() {
        return refused("the path is a link or not a file");
    }
    let file = WaveFile::read(path)?;
    if file.uuid.as_deref() != Some(asset) {
        return refused("another asset is at this place now");
    }
    if !file.is_export() {
        return refused("the file does not say that it is an export");
    }
    file.check_document_is_ours()?;
    Ok(file)
}

/// The new file until it takes its place. It is removed when it does not.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        // After the rename there is nothing at this place.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Gives what tells one state of a file from the next: its size and the time of its last change.
fn state_of(path: &Path) -> Result<(u64, std::time::SystemTime)> {
    let metadata = path.metadata().map_err(|error| disk_error(path, &error))?;
    Ok((metadata.len(), metadata.modified().map_err(|error| disk_error(path, &error))?))
}

impl Store {
    /// Makes or changes an export profile: the data types that may go into a file. The files that have it are written again.
    /// Rights are refused: they stay in the catalogue.
    pub fn set_profile(&self, name: &str, data_types: &[String]) -> Result<()> {
        crate::shared::check_text("the name of the profile", name).map_err(Error::Refused)?;
        for data_type in data_types.iter().filter(|name| *name != NOTE_MARKERS) {
            if data_type_of(data_type)?.tier == Tier::Rights {
                return refused(format!("{data_type}: it stays in the catalogue and goes into no file"));
            }
        }
        self.write(|transaction| {
            transaction.execute("INSERT INTO export_profile VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE SET data_types = excluded.data_types", (name, json!(data_types).to_string()))?;
            sidecar::queue_profile(transaction, Some(name))?;
            queue(transaction, "profile = ?1", name)
        })
    }

    /// Removes an export profile that no file has.
    pub fn remove_profile(&self, name: &str) -> Result<()> {
        self.write(|transaction| {
            let files: i64 = transaction.query_row("SELECT count(*) FROM asset_file WHERE profile = ?1", [name], |row| row.get(0))?;
            if files > 0 {
                return refused(format!("{files} files have the profile {name}"));
            }
            let folders: i64 = transaction.query_row("SELECT count(*) FROM sidecar_folder WHERE profile = ?1", [name], |row| row.get(0))?;
            if folders > 0 {
                return refused(format!("{folders} folders with sidecars have the profile {name}"));
            }
            transaction.execute("DELETE FROM export_profile WHERE name = ?1", [name])?;
            Ok(())
        })
    }

    /// Gives the export profiles: `[{name, data_types}]`.
    pub fn profiles(&self) -> Result<Value> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT name, data_types FROM export_profile ORDER BY name")?;
            let rows = statement.query_map([], |row| Ok(json!({"name": row.get::<_, String>(0)?, "data_types": serde_json::from_str::<Value>(&row.get::<_, String>(1)?).unwrap_or_default()})))?;
            Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
        })
    }

    /// Gives the file at `path` an export profile, and puts it into the queue. None: nothing is written to it any more.
    /// A file of an archived asset is refused.
    pub fn set_file_profile(&self, path: &str, profile: Option<&str>) -> Result<()> {
        self.write(|transaction| {
            let asset: Option<String> = transaction.query_row("SELECT asset_uuid FROM asset_file WHERE path = ?1", [path], |row| row.get(0)).optional()?;
            let asset = asset.ok_or_else(|| Error::NotFound(format!("{path}: no such file in the catalogue")))?;
            let Some(profile) = profile else {
                transaction.execute("DELETE FROM write_back WHERE path = ?1", [path])?;
                transaction.execute("UPDATE asset_file SET profile = NULL WHERE path = ?1", [path])?;
                return Ok(());
            };
            if role_of(transaction, &asset)? != "export" {
                return refused(format!("{path}: the asset is archived, and nothing is written to an archived file"));
            }
            let known: i64 = transaction.query_row("SELECT count(*) FROM export_profile WHERE name = ?1", [profile], |row| row.get(0))?;
            if known == 0 {
                return Err(Error::NotFound(format!("{profile}: no such export profile")));
            }
            transaction.execute("UPDATE asset_file SET profile = ?2 WHERE path = ?1", (path, profile))?;
            queue(transaction, "path = ?1", path)
        })
    }

    /// Puts a file that was refused or failed into the queue again.
    pub fn retry_write_back(&self, path: &str) -> Result<()> {
        self.write(|transaction| {
            let known: i64 = transaction.query_row("SELECT count(*) FROM write_back WHERE path = ?1", [path], |row| row.get(0))?;
            if known == 0 {
                return Err(Error::NotFound(format!("{path}: not in the write-back queue")));
            }
            queue(transaction, "path = ?1", path)
        })
    }

    /// Gives each file of the queue with its state, the newest change first.
    pub fn write_backs(&self) -> Result<Value> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT path, asset_uuid, state, write_back.revision, attempts, message, changed_at FROM write_back JOIN asset_file USING (path) ORDER BY changed_at DESC, path LIMIT 500")?;
            let rows = statement.query_map([], |row| {
                Ok(json!({"path": row.get::<_, String>(0)?, "uuid": row.get::<_, String>(1)?, "state": row.get::<_, String>(2)?, "revision": row.get::<_, i64>(3)?, "attempts": row.get::<_, i64>(4)?, "message": row.get::<_, Option<String>>(5)?, "changed_at": row.get::<_, String>(6)?}))
            })?;
            Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
        })
    }

    /// Gives how long it is until the next file of the queue is due. None: the queue is empty.
    pub fn next_write_back(&self) -> Result<Option<Duration>> {
        let sql = "SELECT min(CASE state WHEN 'running' THEN due + ?1 ELSE due END) - unixepoch() FROM write_back WHERE state IN ('queued', 'running')";
        let seconds: Option<i64> = self.connection().query_row(sql, [LEFT_BEHIND], |row| row.get(0))?;
        Ok(seconds.map(|seconds| Duration::from_secs(seconds.max(0) as u64)))
    }

    /// Writes the next file of the queue that is due. None: there is none. It takes as long as a copy of the file, so call
    /// it from a thread of its own, on a store of its own.
    pub fn run_write_back(&self) -> Result<Option<Outcome>> {
        let Some(job) = self.claim()? else { return Ok(None) };
        let result = self.write_file(&job);
        let path = PathBuf::from(&job.path);
        let (state, message, wait) = match result {
            Ok(()) => return Ok(Some(Outcome { path, state: "done", message: None })),
            Err(Error::Conflict(reason)) => return Ok(Some(Outcome { path, state: "queued", message: Some(reason) })),
            Err(Error::Refused(reason)) => ("refused", reason, 0),
            Err(error) if job.attempts >= MOST_ATTEMPTS => ("failed", error.to_string(), 0),
            Err(error) => ("queued", error.to_string(), FIRST_WAIT << (job.attempts - 1)),
        };
        self.write(|transaction| {
            // Only while the job is still of this worker: an edit in the meantime has queued the file again.
            transaction.execute(&format!("UPDATE write_back SET state = ?3, message = ?4, due = unixepoch() + ?5, changed_at = {NOW} WHERE path = ?1 AND state = 'running' AND claim = ?2"), (&job.path, &job.claim, state, &message, wait))?;
            Ok(())
        })?;
        Ok(Some(Outcome { path, state, message: Some(message) }))
    }

    /// Takes the next file from the queue and gives it with the document that belongs into it.
    pub(crate) fn claim(&self) -> Result<Option<Job>> {
        self.write(|transaction| {
            let sql = format!(
                "UPDATE write_back SET state = 'running', attempts = attempts + 1, due = unixepoch(), claim = hex(randomblob(16)), changed_at = {NOW}
                 WHERE path = (SELECT path FROM write_back WHERE (state = 'queued' AND due <= unixepoch()) OR (state = 'running' AND due + {LEFT_BEHIND} <= unixepoch()) ORDER BY due, path LIMIT 1)
                 RETURNING path, claim, attempts"
            );
            let taken: Option<(String, String, u32)> = transaction.query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?;
            let Some((path, claim, attempts)) = taken else { return Ok(None) };
            let (asset, data_types): (String, String) = transaction.query_row("SELECT asset_uuid, data_types FROM asset_file JOIN export_profile ON name = profile WHERE path = ?1", [&path], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let data_types: Vec<String> = serde_json::from_str(&data_types).map_err(|error| Error::Storage(format!("the export profile of {path}: {error}")))?;
            let document = document(transaction, &asset, Some(&data_types))?;
            let markers = if data_types.iter().any(|name| name == NOTE_MARKERS) { Some(follow::markers(transaction, &asset)?) } else { None };
            Ok(Some(Job { path, asset, claim, attempts, document, markers }))
        })
    }

    /// Makes the new file and puts it in the place of the old one.
    pub(crate) fn write_file(&self, job: &Job) -> Result<()> {
        // Asked before the copy is made, and again in the transaction of the rename.
        self.read(|transaction| crate::holds::check_write(transaction, &job.asset))?;
        let path = Path::new(&job.path);
        let before = state_of(path)?;
        let file = check_file(path, &job.asset)?;
        if job.markers.is_some() {
            file.check_markers_are_ours()?;
        }
        let markers = job.markers.as_deref().unwrap_or_default();
        if file.has(&job.document, markers) {
            return self.finish(job, || Ok(()));
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let unfinished = Unfinished(path.with_file_name(format!(".{name}.{UNFINISHED}")));
        // Left by a program that stopped in the middle. Its name says that it is one of ours.
        let _ = std::fs::remove_file(&unfinished.0);
        file.write_with(path, &unfinished.0, &job.document, markers)?;
        let permissions = path.metadata().map_err(|error| disk_error(path, &error))?.permissions();
        // Only when they differ: a disk that keeps no permissions can refuse any change of them.
        if unfinished.0.metadata().map_err(|error| disk_error(&unfinished.0, &error))?.permissions() != permissions {
            std::fs::set_permissions(&unfinished.0, permissions).map_err(|error| disk_error(&unfinished.0, &error))?;
        }
        self.finish(job, || {
            check_file(path, &job.asset)?;
            if state_of(path)? != before {
                return Err(Error::Storage(format!("{}: another program changed the file", job.path)));
            }
            std::fs::rename(&unfinished.0, path).map_err(|error| disk_error(path, &error))?;
            // The new name goes to the disk too, where a folder can be asked for that (not on Windows).
            let _ = path.parent().map(|folder| std::fs::File::open(folder).and_then(|folder| folder.sync_all()));
            Ok(())
        })
    }

    /// Does `replace` and marks the job as done, in one transaction. Why: nobody can archive the asset between the last
    /// check and the rename.
    fn finish(&self, job: &Job, replace: impl FnOnce() -> Result<()>) -> Result<()> {
        self.write(|transaction| {
            check_claim(transaction, job)?;
            transaction.execute(&format!("UPDATE write_back SET state = 'done', message = NULL, changed_at = {NOW} WHERE path = ?1"), [&job.path])?;
            replace()
        })
    }
}
