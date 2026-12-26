// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TALLY OUT of the X763: the TSL (Television Systems Limited tally protocol) index of each talker in the bridge's
//! tally mappings, `{"index": n, "user": "<login name>"}`.
//!
//! Why: the operator also makes mappings by hand in the bridge's own page. The Tap takes an index no other mapping
//! has, keeps it for the talker (gateways.json `tally_indexes`), and gives its own index up when a mapping made by
//! hand takes it later. A mapping made by hand is never changed by TALLY OUT ON.

use crate::{http, lock, Gateways};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The highest index the bridge takes.
const LAST_INDEX: u64 = 65534;

/// Login name → the index the Tap gave it.
pub(crate) type Kept = BTreeMap<String, u64>;

/// Says whether a mapping of another user than `user` has `index`.
fn used_by_another(mappings: &[Value], user: &str, index: u64) -> bool {
    mappings.iter().any(|mapping| mapping["user"].as_str() != Some(user) && mapping["index"].as_u64() == Some(index))
}

/// Gives the index for `user`: the one kept for it while no other mapping has it, else the lowest that no mapping has
/// and that is kept for nobody else. None: all are taken.
fn free_index(mappings: &[Value], kept: &Kept, user: &str) -> Option<u64> {
    let own = kept.get(user).copied().filter(|index| !used_by_another(mappings, user, *index));
    own.or_else(|| (0..=LAST_INDEX).find(|index| !used_by_another(mappings, user, *index) && !kept.iter().any(|(name, taken)| name != user && taken == index)))
}

/// Gives the index to show for `user`: its mapping's, else the one kept for it while that is still free.
pub(crate) fn shown_index(mappings: &[Value], kept: &Kept, user: &str) -> Option<u64> {
    let mapped = mappings.iter().find(|mapping| mapping["user"].as_str() == Some(user)).and_then(|mapping| mapping["index"].as_u64());
    mapped.or_else(|| kept.get(user).copied().filter(|index| !used_by_another(mappings, user, *index)))
}

/// Moves each mapping the Tap made (the user has the index kept for it) off an index another user's mapping now has.
/// Says whether one moved.
fn give_way(mappings: &mut [Value], kept: &mut Kept) -> bool {
    let mut moved = false;
    for place in 0..mappings.len() {
        let (Some(user), Some(index)) = (mappings[place]["user"].as_str().map(String::from), mappings[place]["index"].as_u64()) else { continue };
        if kept.get(&user) != Some(&index) || !used_by_another(mappings, &user, index) {
            continue;
        }
        if let Some(free) = free_index(mappings, kept, &user) {
            mappings[place]["index"] = json!(free);
            kept.insert(user, free);
            moved = true;
        }
    }
    moved
}

impl Gateways {
    /// Maps (`on`) or unmaps the talker `user` in the bridge's tally. Errors: what the bridge said, or no index is free.
    pub(crate) fn set_tally(&self, user: &str, on: bool) -> Result<(), String> {
        // one read, change and write at a time: two at once could give the same index
        let _writing = lock(&self.tally_writing);
        let (mut tally, mut mappings) = self.tally_settings()?;
        if on {
            if mappings.iter().any(|mapping| mapping["user"].as_str() == Some(user)) {
                return Ok(());
            }
            let index = free_index(&mappings, &self.configuration().tally_indexes, user).ok_or("intercom: no TSL index is free")?;
            mappings.push(json!({"index": index, "user": user}));
            tally["mappings"] = json!(mappings);
            self.put_tally(tally)?;
            lock(&self.configuration).tally_indexes.insert(user.to_string(), index);
            self.keep();
            Ok(())
        } else {
            mappings.retain(|mapping| mapping["user"].as_str() != Some(user));
            tally["mappings"] = json!(mappings);
            self.put_tally(tally)
        }
    }

    /// Gives way to mappings made by hand since the Tap's own were made. `seen`: the mappings of the bridge's status.
    /// Why: the bridge's page can give a mapping an index the Tap already uses; the poll then moves the Tap's.
    pub(crate) fn settle_tally(&self, seen: &[Value]) {
        if !give_way(&mut seen.to_vec(), &mut self.configuration().tally_indexes) {
            return;
        }
        let _writing = lock(&self.tally_writing);
        let Ok((mut tally, mut mappings)) = self.tally_settings() else { return };
        let mut kept = self.configuration().tally_indexes;
        if !give_way(&mut mappings, &mut kept) {
            return;
        }
        tally["mappings"] = json!(mappings);
        if self.put_tally(tally).is_ok() {
            lock(&self.configuration).tally_indexes = kept;
            self.keep();
        }
    }

    /// Reads the tally settings of the bridge and their mappings.
    fn tally_settings(&self) -> Result<(Value, Vec<Value>), String> {
        let settings = http::get(&self.agent, &self.configuration().intercom, "/api/v1/settings")?;
        let mut tally = settings["tally"].clone();
        if !tally.is_object() {
            tally = json!({"production_id": 0, "mappings": []});
        }
        let mappings = tally["mappings"].as_array().cloned().unwrap_or_default();
        Ok((tally, mappings))
    }

    /// Writes the tally settings of the bridge.
    fn put_tally(&self, tally: Value) -> Result<(), String> {
        http::call(&self.agent, "PUT", &self.configuration().intercom, "/api/v1/settings", Some(&json!({"tally": tally}))).map(|_| ())
    }
}
