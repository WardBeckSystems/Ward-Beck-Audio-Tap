// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The migrations: numbered SQL (Structured Query Language) files that bring an empty or an older database to the
//! tables of this program.
//!
//! Each data type numbers its own files from 1, under its own name. Why not one number for all: two people who each
//! add a data type at the same time would both take the next number.
//!
//! - All that is missing runs in one transaction. A failure leaves the database as it was.
//! - `migration` keeps a checksum of each file that ran. A released file that was changed afterwards is refused, because
//!   older databases would then differ from new ones without a sign.

use crate::entry::DataType;
use crate::error::{Error, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};

/// The files of the shared tables.
const CORE: &[&str] = &[include_str!("../migrations/core/1.sql")];
/// Written in the header of the database file, so that it is known as a catalogue ("WBSC").
const APPLICATION: i64 = 0x5742_5343;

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
