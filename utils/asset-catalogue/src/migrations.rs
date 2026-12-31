// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The migrations: numbered SQL (Structured Query Language) files that bring an empty or an older database to the
//! tables of this program.
//!
//! Each data type numbers its own files from 1, under its own name. Why not one number for all: two people who each
//! add a data type at the same time would both take the next number.
//!
//! - All that is missing runs in one transaction. A failure leaves the database as it was.
//! - **A database that has values gets a copy of itself first**, beside it: `<name>.before-migration-<time>-<process>`
//!   (WardBeckSystems/WBSps.ca-Site-building-tools#140). Without the copy nothing is migrated. The newest `KEPT_COPIES` stay.
//! - `migration` keeps a checksum of each file that ran. A released file that was changed afterwards is refused, because
//!   older databases would then differ from new ones without a sign.

use crate::entry::DataType;
use crate::error::{Error, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The files of the shared tables.
const CORE: &[&str] = &[include_str!("../migrations/core/1.sql")];
/// Written in the header of the database file, so that it is known as a catalogue ("WBSC").
const APPLICATION: i64 = 0x5742_5343;

/// What the name of a copy has after the name of the database.
pub(crate) const COPY_MARK: &str = ".before-migration-";
/// The copies that stay. Why: each one is as large as the database.
pub(crate) const KEPT_COPIES: usize = 3;

/// Gives the copies of the database at `path`, the oldest first: their names have the time.
pub(crate) fn copies_of(path: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Vec::new() };
    let start = format!("{}{COPY_MARK}", name.to_string_lossy());
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut copies: Vec<PathBuf> = entries.map(|entry| entry.path()).filter(|copy| copy.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&start))).collect();
    copies.sort();
    copies
}

/// Copies the database beside itself before its tables change, and removes the copies that are too many. None: the database
/// has no file, or no table yet, so there is nothing to lose.
///
/// The copy is made by SQLite (`VACUUM INTO`): it is whole also while another program writes.
fn copy_first(connection: &Connection) -> Result<Option<PathBuf>> {
    let has_list: bool = connection.query_row("SELECT count(*) FROM sqlite_schema WHERE name = 'migration'", [], |row| row.get(0))?;
    let Some(path) = connection.path().filter(|path| !path.is_empty() && has_list).map(PathBuf::from) else { return Ok(None) };
    let time: String = connection.query_row("SELECT strftime('%Y%m%dT%H%M%SZ', 'now')", [], |row| row.get(0))?;
    // Two migrations in one second by one program get two names: the first that is free.
    let named = |number: u32| {
        let mut name = path.as_os_str().to_owned();
        name.push(format!("{COPY_MARK}{time}-{}{}", std::process::id(), if number == 0 { String::new() } else { format!("-{number}") }));
        PathBuf::from(name)
    };
    let copy = (0..).map(named).find(|copy| copy.symlink_metadata().is_err()).unwrap_or_else(|| named(0));
    let place = copy.to_str().ok_or_else(|| Error::Storage(format!("{}: the name is not Unicode text, so no copy can be made before the migration", copy.display())))?;
    connection.execute("VACUUM INTO ?1", [place]).map_err(|error| Error::Storage(format!("no copy of the database could be made before the migration, so nothing was changed: {}: {error}", copy.display())))?;
    let copies = copies_of(&path);
    for old in &copies[..copies.len().saturating_sub(KEPT_COPIES)] {
        // A copy that stays is no fault: the next migration tries again.
        let _ = std::fs::remove_file(old);
    }
    Ok(Some(copy))
}

/// Gives the checksum of a file. The line ends do not count: a Windows checkout can change them.
fn checksum(text: &str) -> String {
    Sha256::digest(text.replace('\r', "").as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Checks that the database is empty or a catalogue.
fn check_application(connection: &Connection) -> Result<()> {
    let application: i64 = connection.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let tables: i64 = connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if application == APPLICATION || (application == 0 && tables == 0) {
        Ok(())
    } else {
        Err(Error::Damaged("the file is a database of another program".into()))
    }
}

/// Gives the files that the database does not have yet: (name, number, text), the shared tables first. `exchange`, `history`,
/// `inheritance`, `storage_tiers`, `sidecars` and `stacks` have names of their own for the same reason as the data types.
fn missing<'types>(connection: &Connection, data_types: &'types [DataType]) -> Result<Vec<(&'types str, i64, &'types str)>> {
    let has_list: bool = connection.query_row("SELECT count(*) FROM sqlite_schema WHERE name = 'migration'", [], |row| row.get(0))?;
    let own = [
        ("core", CORE), ("exchange", crate::exchange::MIGRATIONS), ("history", crate::history::MIGRATIONS), ("inheritance", crate::inheritance::MIGRATIONS),
        ("storage_tiers", crate::storage_tiers::MIGRATIONS), ("sidecars", crate::sidecar::MIGRATIONS), ("stacks", crate::stacks::MIGRATIONS),
    ];
    let parts = own.into_iter().chain(data_types.iter().map(|data_type| (data_type.name, data_type.migrations)));
    let known: Vec<_> = parts.flat_map(|(part, files)| (1i64..).zip(files).map(move |(number, text)| (part, number, *text))).collect();
    if !has_list {
        return Ok(known);
    }
    let mut statement = connection.prepare("SELECT part, number FROM migration")?;
    let done: Vec<(String, i64)> = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    if let Some((part, number)) = done.iter().find(|(part, number)| !known.iter().any(|(name, known_number, _)| name == part && known_number == number)) {
        return Err(Error::Newer(format!("it has {part} {number}, which this version does not know")));
    }
    let mut missing = Vec::new();
    for (part, number, text) in known {
        let stored: Option<String> = connection.query_row("SELECT checksum FROM migration WHERE part = ?1 AND number = ?2", (part, number), |row| row.get(0)).optional()?;
        match stored {
            None => missing.push((part, number, text)),
            Some(stored) if stored == checksum(text) => {}
            Some(_) => return Err(Error::Storage(format!("migration {part} {number} was changed after it ran here; put the change in a new file"))),
        }
    }
    Ok(missing)
}

/// Brings the database to the tables of this program. It writes nothing when nothing is missing.
pub(crate) fn run(connection: &mut Connection, data_types: &[DataType]) -> Result<()> {
    check_application(connection)?;
    if missing(connection, data_types)?.is_empty() {
        return Ok(());
    }
    copy_first(connection)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(&format!(
        "PRAGMA application_id = {APPLICATION};
         CREATE TABLE IF NOT EXISTS migration (part TEXT NOT NULL, number INTEGER NOT NULL, checksum TEXT NOT NULL, ran_at TEXT NOT NULL, PRIMARY KEY (part, number)) STRICT, WITHOUT ROWID;"
    ))?;
    // Asked again inside the transaction: another program may have been first.
    for (part, number, text) in missing(&transaction, data_types)? {
        transaction.execute_batch(text).map_err(|error| match Error::from(error) {
            Error::Storage(reason) => Error::Storage(format!("migration {part} {number}: {reason}")),
            other => other,
        })?;
        transaction.execute("INSERT INTO migration VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", (part, number, checksum(text)))?;
    }
    transaction.commit()?;
    Ok(())
}
