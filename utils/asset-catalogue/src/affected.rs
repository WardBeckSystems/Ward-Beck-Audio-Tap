// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Everything that a bad source affects (WardBeckSystems/WBSps.ca-Site-building-tools#150): the assets that have its audio in them.
//!
//! The walk starts at every bad source together, goes to each asset once, and so ends in a graph with loops. It goes on:
//!
//! - to what was made from an asset: every relation of the family `Family::Lineage`, and a copy in another format;
//! - to the whole that has the asset as a part (`isPartOf`, `hasPart`): the mix of a stem. Not from a whole to its other
//!   parts, and not to a series or a group, which has no audio of its own.

use crate::error::{refused, Result};
use crate::lineage::{edges, Edge};
use crate::store::{uuid_of, Store};
use crate::types::relations::{Family, Side};
use rusqlite::{Connection, Transaction};
use serde_json::{json, Value};
use std::collections::HashSet;

/// The most assets that one walk goes to.
pub(crate) const MOST_WALKED: usize = 200_000;
/// The most assets in one answer.
const MOST_LISTED: usize = 10_000;

/// Tells whether the audio of this end of the edge is in the asset at the other end.
fn affects(edge: &Edge) -> bool {
    match edge.side() {
        Side::Below => edge.meaning.family == Some(Family::Lineage) || edge.meaning.pair == "format",
        Side::Above => edge.meaning.pair == "part",
        Side::Beside => false,
    }
}

/// An asset that was reached.
pub(crate) struct Reached {
    pub uuid: String,
    pub steps: usize,
    /// The bad source that is the nearest, by its place in the list.
    source: usize,
    /// The asset before this one, by its place in the list, and the name of the relation between them. None: a source.
    pub through: Option<(usize, &'static str)>,
}

/// Walks from `sources` over the edges that `goes_on` takes. Gives the sources, then the assets that they affect, the nearest first. False: there are more than `most`.
pub(crate) fn walk(connection: &Connection, sources: Vec<String>, most: usize, goes_on: impl Fn(&Edge) -> Result<bool>) -> Result<(Vec<Reached>, bool)> {
    let mut seen: HashSet<String> = sources.iter().cloned().collect();
    let first = sources.len();
    let mut reached: Vec<Reached> = sources.into_iter().enumerate().map(|(source, uuid)| Reached { uuid, steps: 0, source, through: None }).collect();
    let mut position = 0;
    while position < reached.len() {
        let (steps, source) = (reached[position].steps + 1, reached[position].source);
        for edge in edges(connection, &reached[position].uuid)? {
            if !goes_on(&edge)? || !seen.insert(edge.other.clone()) {
                continue;
            }
            if reached.len() - first == most {
                return Ok((reached, false));
            }
            reached.push(Reached { uuid: edge.other, steps, source, through: Some((position, edge.meaning.name)) });
        }
        position += 1;
    }
    Ok((reached, true))
}

fn files(transaction: &Transaction, uuid: &str) -> Result<Vec<String>> {
    let mut statement = transaction.prepare("SELECT path FROM asset_file WHERE asset_uuid = ?1 ORDER BY path")?;
    let paths = statement.query_map([uuid], |row| row.get(0))?;
    Ok(paths.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// Gives what the assets `sources` affect, over every step: `{count, complete, affected: [{uuid, steps, source, through: {asset,
    /// relation}, in_catalogue, files}]}`, the nearest first.
    ///
    /// - `source` is the nearest of `sources`. Another one can affect the same asset too: `lineage` gives all its ancestors.
    /// - A source is not in the list, also when another source affects it.
    /// - The answer has `limit` assets after the first `offset`, at most `MOST_LISTED`. `count` is that of all of them.
    /// - `complete`: false when there are more than `MOST_WALKED`. `count` is then only what was reached.
    ///
    /// A source does not have to be in the catalogue: what was made from a lost take is found by its relation.
    pub fn affected(&self, sources: &[String], offset: usize, limit: usize) -> Result<Value> {
        self.affected_within(sources, offset, limit, MOST_WALKED)
    }

    pub(crate) fn affected_within(&self, sources: &[String], offset: usize, limit: usize, most: usize) -> Result<Value> {
        let mut known = HashSet::new();
        let mut unique = Vec::new();
        for source in sources {
            let uuid = uuid_of(source)?;
            if known.insert(uuid.clone()) {
                unique.push(uuid);
            }
        }
        if limit == 0 {
            return refused("limit is 1 or more");
        }
        let first = unique.len();
        self.read(|transaction| {
            let (reached, complete) = walk(transaction, unique, most, |edge| Ok(affects(edge)))?;
            let mut is_there = transaction.prepare("SELECT count(*) FROM asset WHERE uuid = ?1")?;
            let affected = reached.iter().skip(first).skip(offset).take(limit.min(MOST_LISTED)).map(|asset| {
                let through = asset.through.map(|(place, relation)| json!({"asset": reached[place].uuid, "relation": relation}));
                let in_catalogue: bool = is_there.query_row([&asset.uuid], |row| row.get(0))?;
                Ok(json!({"uuid": asset.uuid, "steps": asset.steps, "source": reached[asset.source].uuid, "through": through, "in_catalogue": in_catalogue, "files": files(transaction, &asset.uuid)?}))
            });
            let affected = affected.collect::<Result<Vec<Value>>>()?;
            Ok(json!({"count": reached.len() - first, "complete": complete, "affected": affected}))
        })
    }
}

#[cfg(test)]
#[path = "affected_tests.rs"]
mod tests;
