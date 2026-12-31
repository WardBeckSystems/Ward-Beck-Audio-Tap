// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sidecar of an archived recording: its EBUCore document in a file beside it, `take.wav.ebucore.xml`
//! (WardBeckSystems/WBSps.ca-Site-building-tools#163). docs/METADATA-IN-FILES.md has the rules: what goes into a sidecar, what into
//! a header, and which record wins.
//!
//! - The recording is only read. Its metadata is in the catalogue, and the sidecar is a copy of a part of it.
//! - **Off until a person asks**: `set_sidecar_folder` names a folder, and an export profile with the data types that may go
//!   into the sidecars there. Rights and people who did not agree to be named never do.
//! - An edit puts the sidecar into the queue in its own transaction. The worker makes a new file beside the old sidecar and
//!   renames it into place, so nobody sees half of one.
//! - The document has the UUID (Universally Unique Identifier) of the recording and the checksum of its audio, both compared with
//!   the header of the recording before it is written.
//! - **Only a sidecar that this catalogue wrote is replaced.** Every other file with that name stays: one of an older
//!   catalogue, one that a person changed, one of another recording. sidecar_import.rs reads such a one.

use crate::ebucore::sidecar_document;
use crate::error::{refused, Error, Result};
use crate::store::{check_hold, Store, NOW};
use crate::wave::{disk_error, WaveFile};
use crate::write_back::{Outcome, FIRST_WAIT, MOST_ATTEMPTS};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf, MAIN_SEPARATOR_STR};
use std::time::Duration;

/// The tables of this file.
pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/sidecars/1.sql")];
/// What comes behind the whole name of the recording. SPROCKETS and IMPORT have `.json` there, and SPROCKETS `.av.json` too.
pub(crate) const ENDING: &str = ".ebucore.xml";
/// The end of the name of a new sidecar until it takes its place.
const UNFINISHED: &str = "wbs-sidecar";
/// The longest sidecar that is read or written. Why: a damaged or hostile one must not fill the memory.
pub(crate) const LONGEST: u64 = 16 << 20;
/// Of the asset files, those in a folder with sidecars. `?2` is the sign between folders.
const IN_A_FOLDER: &str = "EXISTS (SELECT 1 FROM sidecar_folder WHERE substr(path, 1, length(folder) + 1) = folder || ?2)";

/// One sidecar that this worker took from the queue.
pub(crate) struct Job {
    path: String,
    asset: String,
    /// The checksum of the audio that the catalogue has.
    audio_sha256: Option<String>,
    attempts: u32,
    document: String,
    checksum: String,
}

/// Gives the path of the sidecar of the recording at `path`.
pub(crate) fn sidecar_of(path: &Path) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(ENDING);
    text.into()
}

pub(crate) fn checksum_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Puts the sidecars of an asset into the queue. An export has its metadata in its header, and gets none.
pub(crate) fn queue_asset(transaction: &Transaction, uuid: &str) -> Result<()> {
    queue(transaction, "asset_uuid = ?1", uuid)
}

/// Puts the sidecars into the queue whose folder has this export profile. None: every one, because something of every document
/// changed.
pub(crate) fn queue_profile(transaction: &Transaction, profile: Option<&str>) -> Result<()> {
    match profile {
        Some(profile) => queue(transaction, "?1 IN (SELECT profile FROM sidecar_folder)", profile),
        None => queue(transaction, "path <> ?1", ""),
    }
}

/// Puts the sidecars of the files that `condition` chooses into the queue.
fn queue(transaction: &Transaction, condition: &str, value: &str) -> Result<()> {
    let sql = format!(
        "INSERT INTO sidecar (path, state, due, changed_at)
         SELECT path, 'queued', unixepoch(), {NOW} FROM asset_file JOIN asset ON uuid = asset_uuid WHERE {condition} AND role = 'archived' AND {IN_A_FOLDER}
         ON CONFLICT (path) DO UPDATE SET state = 'queued', attempts = 0, document_sha256 = NULL, due = excluded.due, message = NULL, changed_at = excluded.changed_at"
    );
    transaction.execute(&sql, (value, MAIN_SEPARATOR_STR))?;
    Ok(())
}

/// Tells whether this catalogue may replace the sidecar with this checksum.
pub(crate) fn is_known(transaction: &Transaction, asset: &str, checksum: &str) -> Result<bool> {
    Ok(transaction.query_row("SELECT EXISTS (SELECT 1 FROM sidecar_written WHERE asset_uuid = ?1 AND sha256 = ?2)", (asset, checksum), |row| row.get(0))?)
}

/// Lets this catalogue replace the sidecar with this checksum.
pub(crate) fn make_known(transaction: &Transaction, asset: &str, checksum: &str) -> Result<()> {
    transaction.execute("INSERT INTO sidecar_written VALUES (?1, ?2) ON CONFLICT DO NOTHING", (asset, checksum))?;
    Ok(())
}

/// Reads the headers of the finished recording at `path`. A link is refused: the sidecar would be beside the link.
pub(crate) fn read_recording(path: &Path) -> Result<WaveFile> {
    let metadata = path.symlink_metadata().map_err(|error| disk_error(path, &error))?;
    if !metadata.is_file() {
        return refused(format!("{}: a link or not a file", path.display()));
    }
    WaveFile::read(path)
}

/// Reads the sidecar at `path`. None: there is none.
pub(crate) fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    let fail = |error: std::io::Error| disk_error(path, &error);
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(fail(error)),
        // Not a pipe or a device: reading one can wait for ever.
        Ok(metadata) if !metadata.is_file() => return refused(format!("{}: a link or not a file", path.display())),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).map_err(fail)?.take(LONGEST + 1).read_to_end(&mut bytes).map_err(fail)?;
    if bytes.len() as u64 > LONGEST {
        return refused(format!("{}: longer than {LONGEST} bytes", path.display()));
    }
    Ok(Some(bytes))
}

/// Checks that the recording is the one that the document is about.
fn check_recording(job: &Job) -> Result<()> {
    if job.document.len() as u64 > LONGEST {
        return refused(format!("the document is longer than {LONGEST} bytes, and could not be read again"));
    }
    let file = read_recording(Path::new(&job.path))?;
    if file.uuid.as_deref() != Some(&job.asset) {
        return refused("another asset is at this place now");
    }
    if file.audio_sha256.is_none() {
        return refused("the recording has no checksum of its audio: it is not finished. Register it again when it is");
    }
    if file.audio_sha256 != job.audio_sha256 {
        return refused("the file has another checksum of its audio than the catalogue");
    }
    Ok(())
}

/// Puts the document into the place of the sidecar that this catalogue wrote before. Every other file stays.
fn put_in_place(transaction: &Transaction, job: &Job) -> Result<()> {
    let target = sidecar_of(Path::new(&job.path));
    let fail = |error: std::io::Error| disk_error(&target, &error);
    match read_bytes(&target)? {
        Some(bytes) if bytes == job.document.as_bytes() => return Ok(()),
        Some(bytes) if !is_known(transaction, &job.asset, &checksum_of(&bytes))? => {
            return refused("the sidecar there is not as this catalogue wrote it, and is kept: compare it (GET /api/catalogue?sidecar=), then import or accept it, or move it away");
        }
        _ => {}
    }
    let unfinished = target.with_file_name(format!(".{}.{UNFINISHED}", target.file_name().unwrap_or_default().to_string_lossy()));
    // Left by a program that stopped in the middle. Its name says that it is one of ours, and the transaction keeps other
    // workers away.
    let _ = std::fs::remove_file(&unfinished);
    let written = std::fs::File::create_new(&unfinished).and_then(|mut file| {
        file.write_all(job.document.as_bytes())?;
        // On the disk before it takes its place: a power failure must not leave half a file.
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| std::fs::rename(&unfinished, &target)) {
        let _ = std::fs::remove_file(&unfinished);
        return Err(fail(error));
    }
    // The new name goes to the disk too, where a folder can be asked for that (not on Windows).
    let _ = target.parent().map(|folder| std::fs::File::open(folder).and_then(|folder| folder.sync_all()));
    Ok(())
}

impl Store {
    /// Writes a sidecar beside each archived recording in this folder and the folders in it, now and after each edit. The
    /// export profile has the data types that go in. The nearest folder decides. None: no more sidecars there; those that are
    /// there stay.
    pub fn set_sidecar_folder(&self, folder: &Path, profile: Option<&str>) -> Result<()> {
        let real = folder.canonicalize();
        let Some(profile) = profile else {
            // A folder that is gone can be taken out by the name that it had.
            let named = real.unwrap_or_else(|_| folder.into());
            return self.write(|transaction| {
                if transaction.execute("DELETE FROM sidecar_folder WHERE folder = ?1", [named.to_string_lossy()])? == 0 {
                    return Err(Error::NotFound(format!("{}: no sidecars are written there", named.display())));
                }
                transaction.execute(&format!("DELETE FROM sidecar WHERE path <> ?1 AND NOT {IN_A_FOLDER}"), ("", MAIN_SEPARATOR_STR))?;
                Ok(())
            });
        };
        let real = real.map_err(|error| Error::NotFound(format!("{}: {error}", folder.display())))?;
        if !real.is_dir() || real.parent().is_none() {
            return refused(format!("{}: a folder, and not a whole disk", real.display()));
        }
        let name = real.to_str().ok_or_else(|| Error::Refused(format!("{}: the name is not Unicode text", real.display())))?;
        self.write(|transaction| {
            let is_there: bool = transaction.query_row("SELECT EXISTS (SELECT 1 FROM export_profile WHERE name = ?1)", [profile], |row| row.get(0))?;
            if !is_there {
                return Err(Error::NotFound(format!("{profile}: no such export profile")));
            }
            transaction.execute("INSERT INTO sidecar_folder VALUES (?1, ?2) ON CONFLICT (folder) DO UPDATE SET profile = excluded.profile", (name, profile))?;
            queue_profile(transaction, Some(profile))
        })
    }

    /// Gives the folders with sidecars, and the state of each sidecar, the newest change first:
    /// `{folders: [{folder, profile}], sidecars: [{path, sidecar, uuid, state, attempts, message, changed_at}]}`.
    pub fn sidecars(&self) -> Result<Value> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT folder, profile FROM sidecar_folder ORDER BY folder")?;
            let folders: Vec<Value> = statement.query_map([], |row| Ok(json!({"folder": row.get::<_, String>(0)?, "profile": row.get::<_, String>(1)?})))?.collect::<rusqlite::Result<_>>()?;
            let mut statement = transaction.prepare("SELECT path, asset_uuid, state, attempts, message, changed_at FROM sidecar JOIN asset_file USING (path) ORDER BY changed_at DESC, path LIMIT 500")?;
            let rows = statement.query_map([], |row| {
                let path: String = row.get(0)?;
                Ok(json!({"path": path, "sidecar": sidecar_of(Path::new(&path)), "uuid": row.get::<_, String>(1)?, "state": row.get::<_, String>(2)?, "attempts": row.get::<_, i64>(3)?, "message": row.get::<_, Option<String>>(4)?, "changed_at": row.get::<_, String>(5)?}))
            })?;
            Ok(json!({"folders": folders, "sidecars": rows.collect::<rusqlite::Result<Vec<_>>>()?}))
        })
    }

    /// Gives how long it is until the next sidecar is due. None: the queue is empty.
    pub fn next_sidecar(&self) -> Result<Option<Duration>> {
        let seconds: Option<i64> = self.connection().query_row("SELECT min(due) - unixepoch() FROM sidecar WHERE state = 'queued'", [], |row| row.get(0))?;
        Ok(seconds.map(|seconds| Duration::from_secs(seconds.max(0) as u64)))
    }

    /// Writes the next sidecar that is due. None: there is none. Call it from the thread of the write-back queue.
    pub fn run_sidecar(&self) -> Result<Option<Outcome>> {
        let Some(job) = self.take_sidecar()? else { return Ok(None) };
        let path = sidecar_of(Path::new(&job.path));
        let (state, message, wait) = match self.write_sidecar(&job) {
            Ok(()) => return Ok(Some(Outcome { path, state: "done", message: None })),
            Err(Error::Conflict(reason)) => return Ok(Some(Outcome { path, state: "queued", message: Some(reason) })),
            Err(Error::Refused(reason)) => ("refused", reason, 0),
            Err(error) if job.attempts >= MOST_ATTEMPTS => ("failed", error.to_string(), 0),
            Err(error) => ("queued", error.to_string(), FIRST_WAIT << (job.attempts - 1)),
        };
        self.write(|transaction| {
            // Only while the job is still of this worker: an edit in the meantime has queued the sidecar again.
            let sql = format!("UPDATE sidecar SET state = ?3, message = ?4, due = unixepoch() + ?5, changed_at = {NOW} WHERE path = ?1 AND state = 'queued' AND document_sha256 = ?2");
            transaction.execute(&sql, (&job.path, &job.checksum, state, &message, wait))?;
            Ok(())
        })?;
        Ok(Some(Outcome { path, state, message: Some(message) }))
    }

    /// Takes the next sidecar from the queue and gives it with its document.
    pub(crate) fn take_sidecar(&self) -> Result<Option<Job>> {
        self.write(|transaction| {
            let sql = "SELECT path, asset_uuid, audio_sha256, attempts + 1,
                (SELECT data_types FROM sidecar_folder JOIN export_profile ON name = profile WHERE substr(path, 1, length(folder) + 1) = folder || ?1 ORDER BY length(folder) DESC LIMIT 1)
                FROM sidecar JOIN asset_file USING (path) JOIN asset ON uuid = asset_uuid WHERE state = 'queued' AND due <= unixepoch() ORDER BY due, path LIMIT 1";
            let taken = transaction.query_row(sql, [MAIN_SEPARATOR_STR], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get(2)?, row.get(3)?, row.get::<_, String>(4)?))).optional()?;
            let Some((path, asset, audio_sha256, attempts, data_types)) = taken else { return Ok(None) };
            let data_types: Vec<String> = serde_json::from_str(&data_types).map_err(|error| Error::Storage(format!("the export profile of {path}: {error}")))?;
            let document = sidecar_document(transaction, &asset, &data_types)?;
            let checksum = checksum_of(document.as_bytes());
            // Before the file is written: a stop between the rename and the last transaction must not make it a stranger.
            make_known(transaction, &asset, &checksum)?;
            transaction.execute("UPDATE sidecar SET attempts = ?2, document_sha256 = ?3 WHERE path = ?1", (&path, attempts, &checksum))?;
            Ok(Some(Job { path, asset, audio_sha256, attempts, document, checksum }))
        })
    }

    /// Writes the sidecar and marks the job as done, in one transaction: nobody can place a hold or edit the asset between
    /// the last check and the rename. The recording is looked at before it, because a slow drive must not stop the edits.
    pub(crate) fn write_sidecar(&self, job: &Job) -> Result<()> {
        check_recording(job)?;
        self.write(|transaction| {
            let sql = "SELECT role FROM sidecar JOIN asset_file USING (path) JOIN asset ON uuid = asset_uuid WHERE path = ?1 AND state = 'queued' AND document_sha256 = ?2";
            let role: Option<String> = transaction.query_row(sql, (&job.path, &job.checksum), |row| row.get(0)).optional()?;
            match role.as_deref() {
                None => return Err(Error::Conflict("the asset changed while the sidecar was written; it is in the queue again".into())),
                Some("archived") => check_hold(transaction, &job.asset)?,
                Some(_) => return refused("the asset is an export: its metadata goes into its header"),
            }
            put_in_place(transaction, job)?;
            transaction.execute(&format!("UPDATE sidecar SET state = 'done', message = NULL, changed_at = {NOW} WHERE path = ?1"), [&job.path])?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "sidecar_tests.rs"]
pub(crate) mod tests;
