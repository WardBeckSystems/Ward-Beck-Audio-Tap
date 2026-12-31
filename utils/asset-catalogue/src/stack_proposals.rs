// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which recordings could be a stack (WardBeckSystems/WBSps.ca-Site-building-tools#158). It only proposes, each time with the
//! reasons, and keeps nothing: a person makes the stack, and says the role of each member.
//!
//! There are three reasons, and a title is none of them:
//!
//! - `lineage`: a relation says that one was made from the other, or is a version of it;
//! - `source`: their files name one source by its UUID (Universally Unique Identifier). The source can be lost;
//! - `timecode`: they start at the same timecode and have the same length and sample rate. The timecode 00:00:00:00 does not
//!   count, because a program also writes it when it has none. A timecode has no date: two days can look the same.

use crate::error::Result;
use crate::stacks::{is_stack, stacks_of};
use crate::store::{role_of, uuid_of, Store};
use crate::types::relations::{meaning_of, Family};
use rusqlite::Transaction;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// The most proposals in one answer, and the most reasons and recordings in one proposal.
const MOST_LISTED: usize = 200;
const MOST_IN_PROPOSAL: usize = crate::stacks::MOST_MEMBERS;

/// Which assets belong together. Each asset points at another one of its group, and the last one at itself.
#[derive(Default)]
struct Groups {
    numbers: HashMap<String, usize>,
    uuids: Vec<String>,
    above: Vec<usize>,
    /// The reasons, each with one asset of its group.
    reasons: Vec<(usize, Value)>,
}

impl Groups {
    fn number(&mut self, uuid: &str) -> usize {
        if let Some(number) = self.numbers.get(uuid) {
            return *number;
        }
        let number = self.uuids.len();
        self.numbers.insert(uuid.into(), number);
        self.uuids.push(uuid.into());
        self.above.push(number);
        number
    }

    fn top(&mut self, mut number: usize) -> usize {
        while self.above[number] != number {
            // Shorter for the next question.
            self.above[number] = self.above[self.above[number]];
            number = self.above[number];
        }
        number
    }

    /// Puts all of `uuids` in one group, for this reason.
    fn join(&mut self, uuids: &[String], reason: Value) {
        let numbers: Vec<usize> = uuids.iter().map(|uuid| self.number(uuid)).collect();
        let Some(first) = numbers.first().copied() else { return };
        for number in &numbers[1..] {
            let (one, other) = (self.top(first), self.top(*number));
            self.above[other] = one;
        }
        self.reasons.push((first, reason));
    }

    /// Joins the two ends of every relation of the lineage. The relations of a stack are what was accepted, and prove nothing.
    fn add_lineage(&mut self, transaction: &Transaction) -> Result<()> {
        let mut statement = transaction.prepare(
            "SELECT relation.name, asset_uuid, target_uuid FROM relation JOIN entry USING (entry_id) WHERE target_uuid IS NOT NULL
             AND asset_uuid NOT IN (SELECT asset_uuid FROM stack) AND target_uuid NOT IN (SELECT asset_uuid FROM stack) ORDER BY entry_id",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?;
        for row in rows {
            let (name, asset, target) = row?;
            if meaning_of(&name).is_some_and(|meaning| meaning.family == Some(Family::Lineage)) {
                let reason = json!({"reason": "lineage", "relation": name, "asset": asset, "target": target});
                self.join(&[asset, target], reason);
            }
        }
        Ok(())
    }

    /// Joins the assets whose files name one source, and the source itself.
    fn add_sources(&mut self, transaction: &Transaction) -> Result<()> {
        let mut statement = transaction.prepare("SELECT source_uuid, uuid FROM asset WHERE source_uuid IS NOT NULL ORDER BY source_uuid, uuid")?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (source, uuid) = row?;
            sources.entry(source).or_default().push(uuid);
        }
        for (source, mut assets) in sources {
            let reason = json!({"reason": "source", "source": source, "assets": assets.iter().take(MOST_IN_PROPOSAL).collect::<Vec<_>>()});
            assets.push(source);
            self.join(&assets, reason);
        }
        Ok(())
    }

    /// Joins the assets that start at one timecode and are equally long.
    fn add_timecodes(&mut self, transaction: &Transaction) -> Result<()> {
        let mut statement = transaction.prepare(
            "SELECT start_units, duration_units, sampling_rate, asset_uuid FROM technical_format JOIN entry USING (entry_id) JOIN value_source USING (source_id)
             WHERE kind = 'file' AND start_units > 0 AND duration_units > 0 AND start_rate = sampling_rate AND duration_rate = sampling_rate ORDER BY asset_uuid",
        )?;
        let rows = statement.query_map([], |row| Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get::<_, String>(3)?)))?;
        let mut alike: BTreeMap<(i64, i64, i64), Vec<String>> = BTreeMap::new();
        for row in rows {
            let (key, uuid) = row?;
            alike.entry(key).or_default().push(uuid);
        }
        for ((samples_of_day, samples, sample_rate), assets) in alike.into_iter().filter(|(_, assets)| assets.len() > 1) {
            let listed: Vec<_> = assets.iter().take(MOST_IN_PROPOSAL).collect();
            let reason = json!({"reason": "timecode", "samples_of_day": samples_of_day, "samples": samples, "sample_rate": sample_rate, "assets": listed});
            self.join(&assets, reason);
        }
        Ok(())
    }

    /// Gives each group: its assets, and its reasons.
    fn finish(mut self) -> Vec<(Vec<String>, Vec<Value>)> {
        let mut groups: BTreeMap<usize, (Vec<String>, Vec<Value>)> = BTreeMap::new();
        for number in 0..self.uuids.len() {
            let top = self.top(number);
            groups.entry(top).or_default().0.push(self.uuids[number].clone());
        }
        for (number, reason) in std::mem::take(&mut self.reasons) {
            let top = self.top(number);
            groups.entry(top).or_default().1.push(reason);
        }
        groups.into_values().collect()
    }
}

/// Gives the proposal for one group. None: fewer than two of it are in the catalogue, or all of them are in one stack already.
fn proposal(transaction: &Transaction, assets: Vec<String>, reasons: Vec<Value>) -> Result<Option<Value>> {
    let mut members = Vec::new();
    let mut stacks: Vec<Vec<String>> = Vec::new();
    for uuid in assets {
        // A lost source holds its copies together, and cannot be a member.
        let in_catalogue: bool = transaction.query_row("SELECT count(*) FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?;
        if in_catalogue && !is_stack(transaction, &uuid)? {
            stacks.push(stacks_of(transaction, &uuid)?);
            members.push(uuid);
        }
    }
    let is_accepted = stacks.first().is_some_and(|first| !first.is_empty() && stacks.iter().all(|other| other == first));
    if members.len() < 2 || is_accepted {
        return Ok(None);
    }
    let complete = members.len() <= MOST_IN_PROPOSAL && reasons.len() <= MOST_IN_PROPOSAL;
    let listed: Vec<Value> = members.iter().zip(&stacks).take(MOST_IN_PROPOSAL).map(|(uuid, stacks)| json!({"uuid": uuid, "stack": stacks.first()})).collect();
    let reasons: Vec<Value> = reasons.into_iter().take(MOST_IN_PROPOSAL).collect();
    Ok(Some(json!({"count": members.len(), "members": listed, "reasons": reasons, "complete": complete})))
}

impl Store {
    /// Gives the groups of recordings that could be a stack: `{count, proposals: [{count, members: [{uuid, stack}], reasons, complete}]}`.
    ///
    /// `asset`: only the group with this one in it. `stack` is the stack that a member is in already. The answer has `limit`
    /// proposals after the first `offset`.
    pub fn stack_proposals(&self, asset: Option<&str>, offset: usize, limit: usize) -> Result<Value> {
        let asset = asset.map(uuid_of).transpose()?;
        self.read(|transaction| {
            if let Some(asset) = &asset {
                role_of(transaction, asset)?;
            }
            let mut groups = Groups::default();
            groups.add_lineage(transaction)?;
            groups.add_sources(transaction)?;
            groups.add_timecodes(transaction)?;
            let mut proposals = Vec::new();
            for (assets, reasons) in groups.finish() {
                if asset.as_ref().is_none_or(|asset| assets.contains(asset)) {
                    proposals.extend(proposal(transaction, assets, reasons)?);
                }
            }
            let count = proposals.len();
            Ok(json!({"count": count, "proposals": proposals.into_iter().skip(offset).take(limit.min(MOST_LISTED)).collect::<Vec<_>>()}))
        })
    }
}

#[cfg(test)]
#[path = "stack_proposals_tests.rs"]
mod tests;
