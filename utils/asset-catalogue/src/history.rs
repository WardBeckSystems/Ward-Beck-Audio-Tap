// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The history of the technical and the rights tier (WardBeckSystems/WBSps.ca-Site-building-tools#161): who changed what, when, from
//! which value to which, and why.
//!
//! A record is written in the transaction of its change, so there is never one without the other. A table refuses every
//! change of a record; whoever can write the database file can still change it, as README.md says.
//!
//! What a file gives when it is first registered is not a change and has no record.

use crate::entry::{DataType, Tier};
use crate::error::Result;
use crate::store::{uuid_of, Authority, Edit, Store, NOW};
use rusqlite::Transaction;
use serde_json::{json, Value};

/// The tables of this file.
pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/history/1.sql")];
/// The most records in one answer.
const MOST_RECORDS: u32 = 1000;

/// One change of one value.
pub(crate) struct Change<'change> {
    pub uuid: &'change str,
    pub entry: i64,
    pub data_type: &'change DataType,
    /// Each tier that it changes, with a field of it.
    pub tiers: &'change [(Tier, String)],
    pub old: Option<&'change Value>,
    pub new: Option<&'change Value>,
}

/// Records the change, when it is of a tier above the descriptive one or a privileged action.
pub(crate) fn record(transaction: &Transaction, change: &Change, edit: &Edit) -> Result<()> {
    let privilege = match &edit.authority {
        Authority::Privileged(privilege) => Some(privilege),
        Authority::Operator | Authority::System => None,
    };
    if privilege.is_none() && change.tiers.iter().all(|(tier, _)| *tier == Tier::Descriptive) {
        return Ok(());
    }
    let action = match (change.old, change.new) {
        (None, _) => "add",
        (_, None) => "remove",
        _ => "change",
    };
    let tiers: Vec<Value> = change.tiers.iter().map(|(tier, field)| json!({"tier": tier, "field": field})).collect();
    let authority = if privilege.is_some() { "privileged" } else { "program" };
    // Every caller raises the revision by one at its end.
    let sql = format!(
        "INSERT INTO change_record (asset_uuid, entry_id, data_type, action, tiers, old_value, new_value, revision, changed_at, authority, caller, role, client, declared_name, source_kind, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT revision + 1 FROM asset WHERE uuid = ?1), {NOW}, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"
    );
    let text = |value: Option<&Value>| value.map(Value::to_string);
    transaction.execute(
        &sql,
        rusqlite::params![
            change.uuid, change.entry, change.data_type.name, action, json!(tiers).to_string(), text(change.old), text(change.new), authority,
            privilege.map(|privilege| &privilege.caller), privilege.map(|privilege| &privilege.role), privilege.and_then(|privilege| privilege.client.as_ref()),
            &edit.source.name, &edit.source.kind, privilege.map(|privilege| &privilege.reason)
        ],
    )?;
    Ok(())
}

impl Store {
    /// Gives the records of an asset, or of all of them, the newest first: `limit` of them from before the record `before`.
    /// The old and the new value can have names and rights in them.
    pub fn history(&self, uuid: Option<&str>, before: Option<i64>, limit: u32) -> Result<Value> {
        let uuid = uuid.map(uuid_of).transpose()?;
        self.read(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT record_id, asset_uuid, entry_id, data_type, action, tiers, old_value, new_value, revision, changed_at, authority, caller, role, client, declared_name, source_kind, reason
                 FROM change_record WHERE (?1 IS NULL OR asset_uuid = ?1) AND (?2 IS NULL OR record_id < ?2) ORDER BY record_id DESC LIMIT ?3",
            )?;
            let rows = statement.query_map((uuid, before, limit.min(MOST_RECORDS)), |row| {
                let text = |column: usize| row.get::<_, Option<String>>(column);
                // Written by `record`, and the table checks that it is JSON (JavaScript Object Notation).
                let value = |column: usize| Ok::<_, rusqlite::Error>(text(column)?.and_then(|text| serde_json::from_str::<Value>(&text).ok()));
                Ok(json!({
                    "record": row.get::<_, i64>(0)?, "uuid": text(1)?, "entry_id": row.get::<_, i64>(2)?, "data_type": text(3)?, "action": text(4)?, "tiers": value(5)?,
                    "old": value(6)?, "new": value(7)?, "revision": row.get::<_, i64>(8)?, "changed_at": text(9)?, "authority": text(10)?, "caller": text(11)?, "role": text(12)?,
                    "client": text(13)?, "declared_name": text(14)?, "source_kind": text(15)?, "reason": text(16)?
                }))
            })?;
            Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
        })
    }
}
