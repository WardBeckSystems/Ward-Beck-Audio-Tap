// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The states of an asset: the change, the history, and the list of the purge candidates
//! (WardBeckSystems/WBSps.ca-Site-building-tools#153). types/lifecycle.rs has the states and which can follow which.
//!
//! Nothing here deletes a file. A purge candidate is a line in a list that a person reads.

use crate::error::{refused, Result};
use crate::holds::{covering, history, Declaration};
use crate::store::{add, changed, check_edit, data_type_of, uuid_of, Store};
use crate::types::lifecycle::{last_change, may_follow, State};
use rusqlite::Transaction;
use serde_json::{json, Value};

/// The most assets in one answer.
const MOST_LISTED: usize = 1000;

/// Gives the places where a file of the asset was seen.
fn files(transaction: &Transaction, uuid: &str) -> Result<Vec<String>> {
    let mut statement = transaction.prepare("SELECT path FROM asset_file WHERE asset_uuid = ?1 ORDER BY path")?;
    let paths = statement.query_map([uuid], |row| row.get(0))?;
    Ok(paths.collect::<rusqlite::Result<_>>()?)
}

/// Gives the state of an asset with its history and its holds.
fn life_of(transaction: &Transaction, uuid: &str) -> Result<Value> {
    let state = last_change(transaction, uuid)?.map(|(_, state)| state);
    let covering = covering(transaction, uuid, &[])?;
    let mut next = may_follow(state);
    next.retain(|state| *state != State::PurgeCandidate || !covering.is_held());
    Ok(json!({
        "uuid": uuid, "state": state, "may_become": next, "history": history(transaction, uuid, "lifecycle")?,
        "held": covering.is_held(), "reason": covering.reason(uuid), "holds": covering.holds, "hold_history": history(transaction, uuid, "holds")?,
    }))
}

impl Store {
    /// Gives the state of the asset: `{uuid, state, may_become, history: [{number, from, state, why, by, at}], held, reason, holds: [{hold,
    /// asset, through}], hold_history: [{hold, event, why, by, at}]}`. A `state` of null: nobody declared one.
    pub fn life(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| life_of(transaction, &uuid))
    }

    /// Changes the state. A change that is not allowed is refused with those that are.
    pub fn set_state(&self, uuid: &str, state: State, declaration: &Declaration) -> Result<Value> {
        let (uuid, edit, data_type) = (uuid_of(uuid)?, declaration.edit()?, data_type_of("lifecycle")?);
        self.write(|transaction| {
            check_edit(transaction, &uuid, data_type, &edit)?;
            let last = last_change(transaction, &uuid)?;
            let mut value = json!({"number": last.map_or(1, |last| last.0 + 1), "state": state, "why": declaration.why.trim()});
            if let Some((_, from)) = last {
                value["from"] = json!(from);
            }
            add(transaction, &uuid, data_type, &value, &edit)?;
            changed(transaction, &uuid)?;
            life_of(transaction, &uuid)
        })
    }

    /// Gives the purge candidates, the oldest first: `{count, candidates: [{uuid, since, by, why, held, reason, files}]}`. A hold that
    /// came afterwards does not change the state: the asset is in the list, with `held`.
    pub fn purge_candidates(&self, offset: usize, limit: usize) -> Result<Value> {
        if limit == 0 {
            return refused("limit is 1 or more");
        }
        self.read(|transaction| {
            let sql = "SELECT asset_uuid FROM lifecycle_change JOIN entry USING (entry_id) WHERE state = 'purge_candidate'
                AND number = (SELECT max(number) FROM lifecycle_change AS later JOIN entry AS its ON its.entry_id = later.entry_id WHERE its.asset_uuid = entry.asset_uuid)
                ORDER BY changed_at, asset_uuid";
            let mut statement = transaction.prepare(sql)?;
            let assets: Vec<String> = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            let describe = |uuid: &String| {
                let covering = covering(transaction, uuid, &[])?;
                let last = history(transaction, uuid, "lifecycle")?.pop().unwrap_or_default();
                Ok(json!({"uuid": uuid, "since": last["at"], "by": last["by"], "why": last["why"], "held": covering.is_held(), "reason": covering.reason(uuid), "files": files(transaction, uuid)?}))
            };
            let candidates = assets.iter().skip(offset).take(limit.min(MOST_LISTED)).map(describe).collect::<Result<Vec<Value>>>()?;
            Ok(json!({"count": assets.len(), "candidates": candidates}))
        })
    }
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
