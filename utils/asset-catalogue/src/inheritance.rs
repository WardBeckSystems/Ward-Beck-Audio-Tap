// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which fields of an asset are inherited, and which are its own (WardBeckSystems/WBSps.ca-Site-building-tools#162).
//! propagation.rs carries a correction down the lineage by it.
//!
//! A field is one data type of one asset. When the values have a kind it is one kind: the main titles are one field, and the
//! alternative titles another. `Entry::INHERITED` says which data types can be inherited at all.
//!
//! - A field with values is local, until a correction fills it or a person says that it is inherited.
//! - Every edit of an inherited field makes it local, also the removal of its last value. Except: a field like `note` is of
//!   this file (`Passing::OwnStays`), and an edit of it alone leaves the rest inherited.

use crate::entry::DataType;
use crate::error::{refused, Result};
use crate::fields::Passing;
use crate::history::{self, Change};
use crate::store::{asset, changed, check_edit, data_type_of, uuid_of, values, Edit, Store};
use crate::types::DATA_TYPES;
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The tables of this file.
pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/inheritance/1.sql")];

/// What the catalogue keeps of one field.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Mark {
    Local,
    /// The asset whose values these are. None: a person said that they are inherited, and no correction has come yet.
    Inherited(Option<String>),
}

/// Gives the kind of a value. Empty: it has none.
pub(crate) fn kind_of(value: &Value) -> &str {
    value["kind"].as_str().unwrap_or_default()
}

/// Gives `value` without its fields of these passings. Only the fields of the value itself have one, not those inside them.
pub(crate) fn without(data_type: &DataType, value: &Value, passings: &[Passing]) -> Value {
    let mut value = value.clone();
    if let Some(object) = value.as_object_mut() {
        object.retain(|name, _| !data_type.fields.iter().any(|field| field.name == name && passings.contains(&field.passing)));
    }
    value
}

/// Gives the marks of a data type of an asset, by their kind.
pub(crate) fn marks(connection: &Connection, uuid: &str, data_type: &DataType) -> Result<BTreeMap<String, Mark>> {
    let mut statement = connection.prepare("SELECT kind, state = 'local', origin_uuid FROM inherited_field WHERE asset_uuid = ?1 AND data_type = ?2")?;
    let rows = statement.query_map((uuid, data_type.name), |row| Ok((row.get(0)?, if row.get(1)? { Mark::Local } else { Mark::Inherited(row.get(2)?) })))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Sets the mark of a field. None: it has none.
pub(crate) fn set_mark(transaction: &Transaction, uuid: &str, data_type: &DataType, kind: &str, mark: Option<&Mark>) -> Result<()> {
    transaction.execute("DELETE FROM inherited_field WHERE asset_uuid = ?1 AND data_type = ?2 AND kind = ?3", (uuid, data_type.name, kind))?;
    if let Some(mark) = mark {
        let (state, origin) = match mark {
            Mark::Local => ("local", None),
            Mark::Inherited(origin) => ("inherited", origin.as_ref()),
        };
        transaction.execute("INSERT INTO inherited_field VALUES (?1, ?2, ?3, ?4, ?5)", (uuid, data_type.name, kind, state, origin))?;
    }
    Ok(())
}

/// Gives the entry that this one is a copy of. None: it is no copy.
pub(crate) fn origin_of(connection: &Connection, entry: i64) -> Result<Option<i64>> {
    Ok(connection.query_row("SELECT origin_entry FROM inherited_entry WHERE entry_id = ?1", [entry], |row| row.get(0)).optional()?)
}

pub(crate) fn set_origin(transaction: &Transaction, entry: i64, origin: i64) -> Result<()> {
    transaction.execute("INSERT INTO inherited_entry VALUES (?1, ?2) ON CONFLICT (entry_id) DO UPDATE SET origin_entry = excluded.origin_entry", (entry, origin))?;
    Ok(())
}

/// Makes the field of each of these values local, if it was inherited: a person edited it.
pub(crate) fn make_local(transaction: &Transaction, uuid: &str, data_type: &DataType, edited: &[&Value]) -> Result<()> {
    for value in edited {
        let sql = "UPDATE inherited_field SET state = 'local', origin_uuid = NULL WHERE asset_uuid = ?1 AND data_type = ?2 AND kind = ?3";
        transaction.execute(sql, (uuid, data_type.name, kind_of(value)))?;
    }
    Ok(())
}

/// Does the same after `new` took the place of `old`. When only what is of this file changed, the field stays inherited, and
/// the entry stays the copy of `origin`.
pub(crate) fn after_change(transaction: &Transaction, uuid: &str, data_type: &DataType, (entry, origin): (i64, Option<i64>), old: &Value, new: &Value) -> Result<()> {
    if without(data_type, old, &[Passing::OwnStays]) != without(data_type, new, &[Passing::OwnStays]) {
        return make_local(transaction, uuid, data_type, &[old, new]);
    }
    origin.map_or(Ok(()), |origin| set_origin(transaction, entry, origin))
}

/// Gives the state of every field of the asset that has a value or a mark: `{data_type, kind, state, from}`.
pub(crate) fn states(connection: &Connection, uuid: &str) -> Result<Value> {
    let mut states = Vec::new();
    for data_type in DATA_TYPES.iter().filter(|data_type| data_type.inherited.is_some()) {
        let marks = marks(connection, uuid, data_type)?;
        let mut kinds: BTreeSet<String> = marks.keys().cloned().collect();
        kinds.extend(values(connection, uuid, data_type)?.iter().map(|kept| kind_of(&kept.value).to_string()));
        for kind in kinds {
            let (state, from) = match marks.get(&kind) {
                Some(Mark::Inherited(origin)) => ("inherited", origin.as_ref()),
                Some(Mark::Local) | None => ("local", None),
            };
            states.push(json!({"data_type": data_type.name, "kind": Some(kind).filter(|kind| !kind.is_empty()), "state": state, "from": from}));
        }
    }
    Ok(Value::Array(states))
}

/// Checks that the data type can be inherited and has this kind. Gives the kind as the tables have it.
fn check_kind<'kind>(data_type: &DataType, kind: Option<&'kind str>) -> Result<&'kind str> {
    match (data_type.inherited, kind) {
        (None, _) => refused(format!("{}: it belongs to its own file and is never inherited", data_type.name)),
        (Some([]), None) => Ok(""),
        (Some([]), Some(_)) => refused(format!("{}: it has no kinds", data_type.name)),
        (Some(kinds), Some(kind)) if kinds.contains(&kind) => Ok(kind),
        (Some(kinds), _) => refused(format!("{}: kind is one of {}", data_type.name, kinds.join(", "))),
    }
}

impl Store {
    /// Says that a field of the asset is local, so that no correction changes it, or that it is inherited, so that the next one
    /// does. Its values stay until then. The tier of the data type counts as for an edit of a value.
    pub fn set_inheritance(&self, uuid: &str, data_type: &str, kind: Option<&str>, is_local: bool, edit: &Edit) -> Result<Value> {
        let (uuid, data_type) = (uuid_of(uuid)?, data_type_of(data_type)?);
        let kind = check_kind(data_type, kind)?;
        self.write(|transaction| {
            check_edit(transaction, &uuid, data_type, edit)?;
            let before = marks(transaction, &uuid, data_type)?.remove(kind);
            let first = values(transaction, &uuid, data_type)?.into_iter().find(|kept| kind_of(&kept.value) == kind);
            let after = match (is_local, &before, &first) {
                (true, _, _) => Some(Mark::Local),
                (false, Some(Mark::Inherited(_)), _) => before.clone(),
                (false, _, Some(_)) => Some(Mark::Inherited(None)),
                (false, _, None) => None,
            };
            if before == after {
                return asset(transaction, &uuid);
            }
            set_mark(transaction, &uuid, data_type, kind, after.as_ref())?;
            let state = |is_local: bool| json!({"kind": kind, "inheritance": if is_local { "local" } else { "inherited" }});
            let (old, new) = (state(!is_local), state(is_local));
            let change = Change { uuid: &uuid, entry: first.map_or(0, |kept| kept.entry), data_type, tiers: &[(data_type.tier, "inheritance".into())], old: Some(&old), new: Some(&new) };
            history::record(transaction, &change, edit)?;
            changed(transaction, &uuid)?;
            asset(transaction, &uuid)
        })
    }
}
