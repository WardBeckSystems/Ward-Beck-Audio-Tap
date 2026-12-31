// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a hold covers, and the question that comes before every deletion, move or replacement
//! (WardBeckSystems/WBSps.ca-Site-building-tools#153).
//!
//! A hold on an asset covers, over every step of the lineage graph:
//!
//! - **what is needed for it**: what it was made from, its parts, what it requires. Without them it cannot be made again or
//!   proved;
//! - **what came of it**: what was made from it, the whole that it is a part of, its copies in other formats.
//!
//! It does not cover what is beside it: another export of the same source has no hold through this one. Every relation with a
//! direction counts, and what a file itself names as its source, also when a person removed that relation. Only the order in a
//! sequence and `isRelatedTo` do not count.
//!
//! What cannot be followed to its end counts as held.

use crate::error::{refused, Error, Result};
use crate::lineage::{edges, Edge};
use crate::entry::DataType;
use crate::store::{changed, check_edit, data_type_of, role_of, uuid_of, values, Edit, Source, Store};
use crate::types::lifecycle::{last_change, State};
use crate::types::relations::{Family, Side};
use crate::write_back::queue_asset;
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

/// The most assets that one walk goes to.
const MOST_WALKED: usize = 200_000;
/// The active holds: those that were placed and not lifted.
const ACTIVE: &str = "SELECT asset_uuid, hold_uuid FROM hold_event JOIN entry USING (entry_id) WHERE event = 'placed'
    AND NOT EXISTS (SELECT 1 FROM hold_event AS other WHERE other.hold_uuid = hold_event.hold_uuid AND other.event = 'lifted')";

/// The data types that are a history: nothing in them is changed or removed, and a hold does not close them.
pub(crate) const HISTORIES: [&str; 2] = ["lifecycle", "holds"];

/// How the asset that was asked for belongs to the one with the hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Through {
    Itself,
    /// It came from the held one, or has it as a part.
    MadeFrom,
    /// The held one came from it, or has it as a part.
    NeededFor,
}

/// An active hold that covers an asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hold {
    pub hold: String,
    /// The asset that has the hold.
    pub asset: String,
    pub through: Through,
}

/// Every hold on one asset.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Covering {
    pub holds: Vec<Hold>,
    /// True: the lineage is too large to follow to its end, so a hold can be missing here.
    pub is_cut_short: bool,
}

impl Covering {
    pub fn is_held(&self) -> bool {
        self.is_cut_short || !self.holds.is_empty()
    }

    /// Gives why nothing may be deleted. None: it is free.
    pub fn reason(&self, asset: &str) -> Option<String> {
        match self.holds.first() {
            Some(hold) if hold.through == Through::Itself => Some(format!("{asset} is under the legal hold {}", hold.hold)),
            Some(hold) => Some(format!("{asset} belongs to {}, which is under the legal hold {}", hold.asset, hold.hold)),
            None if self.is_cut_short => Some(format!("the lineage of {asset} is too large to follow, so it counts as held")),
            None => None,
        }
    }

    pub(crate) fn check(&self, asset: &str) -> Result<()> {
        self.reason(asset).map_or(Ok(()), refused)
    }
}

/// Gives the active holds of each asset that has one.
fn active(connection: &Connection) -> Result<HashMap<String, Vec<String>>> {
    let mut statement = connection.prepare(&format!("{ACTIVE} ORDER BY entry_id"))?;
    let mut holds: HashMap<String, Vec<String>> = HashMap::new();
    for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
        let (asset, hold): (String, String) = row?;
        holds.entry(asset).or_default().push(hold);
    }
    Ok(holds)
}

/// Tells whether a hold goes over this relation: `Side::Above` is to what is needed for an asset, and `Side::Below` to what came of
/// it. A whole comes of its parts, so it is below them here, other than in the relation. What is the same asset is on both sides.
fn follows(edge: &Edge, side: Side) -> bool {
    match edge.meaning.family {
        Some(Family::Whole) => edge.side() == side.opposite(),
        Some(Family::Sequence) => false,
        _ => edge.meaning.pair == "same" || edge.side() == side,
    }
}

/// Gives the assets that the files name as a source: those of `uuid`, or those that name it.
fn named_in_files(connection: &Connection, uuid: &str, side: Side) -> Result<Vec<String>> {
    let sql = if side == Side::Above { "SELECT source_uuid FROM asset WHERE uuid = ?1 AND source_uuid IS NOT NULL" } else { "SELECT uuid FROM asset WHERE source_uuid = ?1" };
    let mut statement = connection.prepare(sql)?;
    let others = statement.query_map([uuid], |row| row.get(0))?;
    Ok(others.collect::<rusqlite::Result<_>>()?)
}

/// Walks from `start` to one side, over every step. Gives `start` and what it reached. False: there are more than `most`.
fn walk(connection: &Connection, start: Vec<String>, side: Side, most: usize) -> Result<(Vec<String>, bool)> {
    let mut seen: HashSet<String> = start.iter().cloned().collect();
    let mut reached = start;
    let mut position = 0;
    while position < reached.len() {
        if reached.len() > most {
            return Ok((reached, false));
        }
        let by_relation = edges(connection, &reached[position])?.into_iter().filter(|edge| follows(edge, side)).map(|edge| edge.other);
        for other in by_relation.chain(named_in_files(connection, &reached[position], side)?) {
            if seen.insert(other.clone()) {
                reached.push(other);
            }
        }
        position += 1;
    }
    Ok((reached, true))
}

/// Gives every active hold that covers the asset. `sources`: what its file names as its source, for a file that the catalogue
/// does not know.
pub(crate) fn covering(connection: &Connection, uuid: &str, sources: &[String]) -> Result<Covering> {
    covering_within(connection, uuid, sources, MOST_WALKED)
}

pub(crate) fn covering_within(connection: &Connection, uuid: &str, sources: &[String], most: usize) -> Result<Covering> {
    let active = active(connection)?;
    let mut covering = Covering::default();
    if active.is_empty() {
        return Ok(covering);
    }
    let start = |sources: &[String]| std::iter::once(uuid.to_string()).chain(sources.iter().filter(|source| *source != uuid).cloned()).collect::<Vec<_>>();
    for (side, through, start) in [(Side::Above, Through::MadeFrom, start(sources)), (Side::Below, Through::NeededFor, start(&[]))] {
        let (reached, complete) = walk(connection, start, side, most)?;
        covering.is_cut_short |= !complete;
        for asset in reached {
            for hold in active.get(&asset).into_iter().flatten() {
                let through = if asset == uuid { Through::Itself } else { through };
                if !covering.holds.iter().any(|known| known.hold == *hold) {
                    covering.holds.push(Hold { hold: hold.clone(), asset: asset.clone(), through });
                }
            }
        }
    }
    Ok(covering)
}

/// Gives the asset and all that a hold on it covers. False: there is more.
fn covered_by(connection: &Connection, asset: &str) -> Result<(HashSet<String>, bool)> {
    let (above, all_above) = walk(connection, vec![asset.into()], Side::Above, MOST_WALKED)?;
    let (below, all_below) = walk(connection, vec![asset.into()], Side::Below, MOST_WALKED)?;
    Ok((above.into_iter().chain(below).collect(), all_above && all_below))
}

/// Gives every asset that an active hold covers. False: there are more.
pub(crate) fn every_covered(connection: &Connection) -> Result<(HashSet<String>, bool)> {
    let (mut covered, mut complete) = (HashSet::new(), true);
    for asset in active(connection)?.keys() {
        let (more, is_all) = covered_by(connection, asset)?;
        covered.extend(more);
        complete &= is_all;
    }
    Ok((covered, complete))
}

/// Checks that an entry may be changed or removed. The history of the states and of the holds stays as it is, and a relation of a
/// held asset stays too: without it the hold would cover less.
pub(crate) fn check_removal(transaction: &Transaction, uuid: &str, data_type: &DataType, entry: i64) -> Result<()> {
    if HISTORIES.contains(&data_type.name) {
        return refused(format!("{}: the history is never changed", data_type.name));
    }
    if data_type.name != "relations" {
        return Ok(());
    }
    crate::store::check_hold(transaction, uuid)?;
    let target: Option<String> = transaction.query_row("SELECT target_uuid FROM relation WHERE entry_id = ?1", [entry], |row| row.get(0)).optional()?.flatten();
    target.map_or(Ok(()), |target| crate::store::check_hold(transaction, &target))
}

/// Checks that the export files of the asset may be replaced by new ones: it is not held, and it is not in the state `archived`.
pub(crate) fn check_write(transaction: &Transaction, uuid: &str) -> Result<()> {
    if last_change(transaction, uuid)?.is_some_and(|(_, state)| state == State::Archived) {
        return refused("the state of the asset is archived: nothing is written into its files");
    }
    crate::store::check_hold(transaction, uuid)
}

/// Who asks for a change of the state or for a hold, and why. Both are needed.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub by: String,
    pub why: String,
}

impl Declaration {
    /// Gives the edit of this person. The states and the holds are of the tier `Rights`, which only these calls may change.
    pub(crate) fn edit(&self) -> Result<Edit> {
        crate::shared::check_text("by", &self.by).map_err(Error::Refused)?;
        crate::shared::check_text("why", &self.why).map_err(Error::Refused)?;
        Ok(Edit::by_system(Source { name: Some(self.by.trim().into()), ..Source::of("operator") }))
    }
}

/// What a program knows of the file that it wants to delete, move or replace.
#[derive(Debug, Clone, Default)]
pub struct Question {
    /// The UUID (Universally Unique Identifier) of the asset. None: the file has none, or it could not be read.
    pub uuid: Option<String>,
    /// What the file names as its source.
    pub source: Option<String>,
    pub path: Option<String>,
}

/// Gives the held assets that had a file at this place, when a hold covers them now.
fn held_at(connection: &Connection, path: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare("SELECT asset_uuid FROM held_file WHERE path = ?1 UNION SELECT asset_uuid FROM asset_file WHERE path = ?1")?;
    let assets = statement.query_map([path], |row| row.get(0))?;
    Ok(assets.collect::<rusqlite::Result<_>>()?)
}

/// Gives every asset that the question can mean.
fn assets_of(connection: &Connection, question: &Question) -> Result<Vec<String>> {
    let mut assets: Vec<String> = question.uuid.as_deref().map(uuid_of).transpose()?.into_iter().collect();
    if let Some(path) = &question.path {
        assets.extend(held_at(connection, path)?);
        // The catalogue has the path without links in it.
        if let Some(real) = Path::new(path).canonicalize().ok().and_then(|real| real.to_str().map(String::from)).filter(|real| real != path) {
            assets.extend(held_at(connection, &real)?);
        }
    }
    Ok(assets)
}

/// Gives why the file may not go. None: it is free.
pub(crate) fn reason_against(connection: &Connection, question: &Question) -> Result<Option<String>> {
    let sources: Vec<String> = question.source.as_deref().map(uuid_of).transpose()?.into_iter().collect();
    for asset in assets_of(connection, question)? {
        if let Some(reason) = covering(connection, &asset, &sources)?.reason(&asset) {
            return Ok(Some(reason));
        }
    }
    let is_unknown = question.uuid.is_none();
    Ok((is_unknown && !active(connection)?.is_empty()).then(|| "the file does not say which asset it is, and there are legal holds".into()))
}

impl Store {
    /// Answers the question whether the file of an asset may be deleted, moved or replaced. None: it may. Else it gives why not.
    /// An error means that nobody knows, and then it may not.
    pub fn why_held(&self, question: &Question) -> Result<Option<String>> {
        self.read(|transaction| reason_against(transaction, question))
    }

    /// Gives every hold that covers the asset.
    pub fn covering(&self, uuid: &str) -> Result<Covering> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| covering(transaction, &uuid, &[]))
    }

    /// Puts a hold on the asset. Gives its UUID.
    pub fn place_hold(&self, uuid: &str, declaration: &Declaration) -> Result<String> {
        let (uuid, edit, hold) = (uuid_of(uuid)?, declaration.edit()?, Uuid::now_v7().to_string());
        self.write(|transaction| {
            add_event(transaction, &uuid, &hold, "placed", declaration, &edit)?;
            changed(transaction, &uuid)?;
            // From now on, so that a file that goes before the first look is missed too.
            crate::held_files::note_places(transaction)?;
            Ok(hold.clone())
        })
    }

    /// Lifts a hold. The asset is then in the state that it had, unless another hold covers it. `note` runs before it is kept:
    /// when it fails, the hold stays.
    pub fn lift_hold(&self, hold: &str, declaration: &Declaration, note: impl FnOnce(&str) -> Result<()>) -> Result<String> {
        let (hold, edit) = (uuid_of(hold)?, declaration.edit()?);
        self.write(|transaction| {
            let sql = "SELECT asset_uuid FROM hold_event JOIN entry USING (entry_id) WHERE hold_uuid = ?1 AND event = 'placed'";
            let asset: Option<String> = transaction.query_row(sql, [&hold], |row| row.get(0)).optional()?;
            let asset = asset.ok_or_else(|| Error::NotFound(format!("{hold}: no such hold in the catalogue")))?;
            add_event(transaction, &asset, &hold, "lifted", declaration, &edit)?;
            changed(transaction, &asset)?;
            // The write-back refused the exports while they were held: they get what was edited just before the hold.
            for other in covered_by(transaction, &asset)?.0 {
                queue_asset(transaction, &other)?;
            }
            note(&asset)?;
            Ok(asset)
        })
    }

    /// Gives the UUID of every hold that the catalogue knows, active or lifted.
    pub fn known_holds(&self) -> Result<HashSet<String>> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT hold_uuid FROM hold_event WHERE event = 'placed'")?;
            let holds = statement.query_map([], |row| row.get(0))?;
            Ok(holds.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Gives the active holds, the newest first: `[{hold, asset, why, by, at, covers, is_complete}]`. `covers` is the number of
    /// assets, with the held one.
    pub fn active_holds(&self) -> Result<Value> {
        self.read(|transaction| {
            let mut holds = Vec::new();
            for asset in active(transaction)?.into_keys() {
                let (covered, is_complete) = covered_by(transaction, &asset)?;
                let events = history(transaction, &asset, "holds")?;
                let lifted: Vec<_> = events.iter().filter(|event| event["event"] == "lifted").map(|event| event["hold"].clone()).collect();
                for mut event in events.into_iter().filter(|event| !lifted.contains(&event["hold"])) {
                    event["asset"] = json!(asset);
                    event["covers"] = json!(covered.len());
                    event["is_complete"] = json!(is_complete);
                    holds.push(event);
                }
            }
            holds.sort_by(|one, other| other["at"].as_str().cmp(&one["at"].as_str()));
            Ok(json!(holds))
        })
    }
}

fn add_event(transaction: &Transaction, asset: &str, hold: &str, event: &str, declaration: &Declaration, edit: &Edit) -> Result<()> {
    let data_type = data_type_of("holds")?;
    check_edit(transaction, asset, data_type, edit)?;
    let is_new = crate::store::add(transaction, asset, data_type, &json!({"hold": hold, "event": event, "why": declaration.why.trim()}), edit)?;
    if is_new { Ok(()) } else { refused(format!("the hold {hold} was {event} before")) }
}

/// Gives the values of a history with who and when: each value, and `by` and `at` in it.
pub(crate) fn history(transaction: &Transaction, uuid: &str, data_type: &str) -> Result<Vec<Value>> {
    role_of(transaction, uuid)?;
    let mut statement = transaction.prepare("SELECT value_source.name, changed_at FROM entry JOIN value_source USING (source_id) WHERE asset_uuid = ?1 AND data_type = ?2 ORDER BY position")?;
    let who: Vec<(Option<String>, String)> = statement.query_map([uuid, data_type], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let kept = values(transaction, uuid, data_type_of(data_type)?)?;
    Ok(kept.into_iter().zip(who).map(|(kept, (by, at))| {
        let mut value = kept.value;
        value["by"] = json!(by);
        value["at"] = json!(at);
        value
    }).collect())
}

#[cfg(test)]
#[path = "holds_tests.rs"]
mod tests;
