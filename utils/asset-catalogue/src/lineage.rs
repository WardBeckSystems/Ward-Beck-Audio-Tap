// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lineage graph (WardBeckSystems/WBSps.ca-Site-building-tools#183, the base of #150): the relations between assets,
//! read from both ends. types/relations.rs has the names and keeps each edge once.

use crate::error::{Error, Result};
use crate::store::{uuid_of, Store};
use crate::types::relations::{meaning_of, Family, Meaning, Side};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashSet;

/// The most relations, the most ancestors and the most descendants in one answer.
pub(crate) const MOST_STEPS: usize = 10_000;

/// One relation between two assets, seen from one of them.
pub(crate) struct Edge {
    pub entry: i64,
    pub meaning: &'static Meaning,
    /// The asset at the other end.
    pub other: String,
    /// True: this asset declares the relation. False: the other one does.
    pub own: bool,
}

impl Edge {
    /// Where the other asset is, seen from this one.
    pub fn side(&self) -> Side {
        if self.own { self.meaning.side } else { self.meaning.side.opposite() }
    }
}

/// An asset that was reached, and over how many edges.
pub(crate) struct Step {
    pub uuid: String,
    pub steps: usize,
}

/// Gives every relation that has the asset at one of its ends.
pub(crate) fn edges(connection: &Connection, uuid: &str) -> Result<Vec<Edge>> {
    let mut statement = connection.prepare(
        "SELECT entry_id, relation.name, target_uuid, 1 FROM entry JOIN relation USING (entry_id) WHERE asset_uuid = ?1 AND data_type = 'relations' AND target_uuid IS NOT NULL
         UNION ALL SELECT entry_id, relation.name, asset_uuid, 0 FROM relation JOIN entry USING (entry_id) WHERE target_uuid = ?1
         ORDER BY 1",
    )?;
    let rows = statement.query_map([uuid], |row| Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(2)?, row.get(3)?)))?;
    let mut edges = Vec::new();
    for row in rows {
        let (entry, name, other, own) = row?;
        // Every name was checked before it was kept.
        let meaning = meaning_of(&name).ok_or_else(|| Error::Storage(format!("relation {entry}: unknown name {name}")))?;
        edges.push(Edge { entry, meaning, other, own });
    }
    Ok(edges)
}

/// Follows the relations of one family from the asset to one side, the nearest first. It gives each asset once, and no more
/// than `most`. The asset itself is not in the answer.
pub(crate) fn reach(connection: &Connection, uuid: &str, family: Family, side: Side, most: usize) -> Result<Vec<Step>> {
    let mut seen = HashSet::from([uuid.to_string()]);
    let mut reached = vec![Step { uuid: uuid.into(), steps: 0 }];
    let mut position = 0;
    while position < reached.len() && reached.len() <= most {
        let steps = reached[position].steps + 1;
        for edge in edges(connection, &reached[position].uuid)? {
            if edge.meaning.family == Some(family) && edge.side() == side && seen.insert(edge.other.clone()) {
                reached.push(Step { uuid: edge.other, steps });
            }
        }
        position += 1;
    }
    reached.remove(0);
    reached.truncate(most);
    Ok(reached)
}

impl Store {
    /// Gives the relations of an asset from both ends, and what it was made from and what was made from it, over every step:
    ///
    /// - `relations`: `{entry_id, relation, asset, target, side}`. `asset` declares it; `side` is where the other end is,
    ///   seen from the asset that was asked for.
    /// - `ancestors` and `descendants`: `{uuid, steps, in_catalogue}`, by the relations of the family `Family::Lineage`.
    /// - `complete`: false when there are more than `MOST_STEPS` in one of the three.
    ///
    /// The asset may be one that only a relation names: what was made from a lost source can still be found.
    pub fn lineage(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            let in_catalogue = |uuid: &str| transaction.query_row("SELECT count(*) FROM asset WHERE uuid = ?1", [uuid], |row| row.get::<_, bool>(0));
            let mut edges = edges(transaction, &uuid)?;
            let every_edge = edges.len() <= MOST_STEPS;
            if edges.is_empty() && !in_catalogue(&uuid)? {
                return Err(Error::NotFound(format!("{uuid}: no such asset in the catalogue, and no relation names it")));
            }
            edges.truncate(MOST_STEPS);
            let relations: Vec<Value> = edges
                .iter()
                .map(|edge| {
                    let (asset, target) = if edge.own { (&uuid, &edge.other) } else { (&edge.other, &uuid) };
                    json!({"entry_id": edge.entry, "relation": edge.meaning.name, "asset": asset, "target": target, "side": edge.side()})
                })
                .collect();
            let side = |side| -> Result<(Vec<Value>, bool)> {
                // One more than the limit shows that there are more.
                let mut reached = reach(transaction, &uuid, Family::Lineage, side, MOST_STEPS + 1)?;
                let complete = reached.len() <= MOST_STEPS;
                reached.truncate(MOST_STEPS);
                let steps = reached.iter().map(|step| Ok(json!({"uuid": step.uuid, "steps": step.steps, "in_catalogue": in_catalogue(&step.uuid)?})));
                Ok((steps.collect::<Result<_>>()?, complete))
            };
            let ((ancestors, every_ancestor), (descendants, every_descendant)) = (side(Side::Above)?, side(Side::Below)?);
            Ok(json!({"uuid": uuid, "relations": relations, "ancestors": ancestors, "descendants": descendants, "complete": every_edge && every_ancestor && every_descendant}))
        })
    }
}
