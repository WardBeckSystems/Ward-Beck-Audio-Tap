// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What goes out of the cache, and what stays (WardBeckSystems/WBSps.ca-Site-building-tools#153).
//!
//! Everything in the cache can be made again, and still nothing goes that
//!
//! - is under a legal hold, or of which nobody can tell that it is not: the `Guard` is asked;
//! - is being made or waits for its turn;
//! - somebody reads now.
//!
//! What has not been used for the longest time goes first. A dry run gives the same list and deletes nothing. By itself the cache
//! deletes nothing until a period is set (`Settings::expire_days`): a full cache then takes no new proxies.

use crate::cache::Key;
use crate::Proxies;
use serde_json::{json, Value};
use std::collections::{hash_map, HashMap};
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};
use uuid::Uuid;

/// Tells for each recording whether what belongs to it may be deleted or replaced. An error is the reason why not. A recording
/// without an answer stays.
pub type Guard = Box<dyn Fn(&[Uuid]) -> HashMap<Uuid, Result<(), String>> + Send + Sync>;

/// Asks the guard for one recording.
pub(crate) fn may_go(guard: &Guard, identifier: Uuid) -> Result<(), String> {
    guard(&[identifier]).remove(&identifier).unwrap_or_else(|| Err("nobody can tell whether it is under a legal hold".into()))
}

/// What has to go. At least one of the two; what one of them names goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rule {
    /// What was not used for so long.
    pub unused_for: Option<Duration>,
    /// So many bytes stay at most.
    pub most_bytes: Option<u64>,
}

/// One recording in the cache that the rule names.
struct Named {
    key: Key,
    size: u64,
    used: SystemTime,
    by: &'static str,
}

impl Rule {
    /// Gives what the rule names, what was not used for the longest time first. `contents` is what the cache has.
    fn names(&self, mut contents: Vec<(Key, u64, SystemTime)>, now: SystemTime, stays: impl Fn(&Key) -> bool) -> (Vec<Named>, Vec<Named>) {
        contents.sort_by_key(|(_, _, used)| *used);
        let mut left: u64 = contents.iter().map(|(_, size, _)| size).sum();
        let (mut goes, mut kept) = (Vec::new(), Vec::new());
        for (key, size, used) in contents {
            // A time that is still to come is a clock that was changed: it is not old.
            let is_old = self.unused_for.is_some_and(|longest| now.duration_since(used).is_ok_and(|unused| unused >= longest));
            let is_too_much = self.most_bytes.is_some_and(|most| left > most);
            if !is_old && !is_too_much {
                continue;
            }
            let named = Named { key, size, used, by: if is_old { "age" } else { "size" } };
            if stays(&named.key) {
                kept.push(named);
            } else {
                left -= size;
                goes.push(named);
            }
        }
        (goes, kept)
    }
}

fn describe(named: &Named, now: SystemTime) -> Value {
    let unused = now.duration_since(named.used).unwrap_or_default().as_secs();
    json!({"uuid": named.key.identifier.to_string(), "bytes": named.size, "unused_seconds": unused, "by": named.by})
}

/// Counts somebody who reads a recording, until it goes away.
pub(crate) struct Reading<'proxies>(&'proxies Proxies, Uuid);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        let mut readers = self.0 .0.readers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = readers.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                readers.remove(&self.1);
            }
        }
    }
}

impl Proxies {
    pub(crate) fn reading(&self, identifier: Uuid) -> Reading<'_> {
        *self.0.readers.lock().unwrap_or_else(PoisonError::into_inner).entry(identifier).or_default() += 1;
        Reading(self, identifier)
    }

    /// Gives why the recording is in use. None: it is not.
    fn in_use(&self, identifier: Uuid) -> Option<String> {
        if self.state().is_busy_with(identifier) {
            return Some("it is being made".into());
        }
        self.0.is_read(identifier).then(|| "somebody reads it now".into())
    }

    /// Gives why each recording of the cache has to stay. One that is not in the answer may go.
    fn reasons_to_stay(&self, contents: &[(Key, u64, SystemTime)]) -> HashMap<Uuid, String> {
        let identifiers: Vec<Uuid> = contents.iter().map(|(key, ..)| key.identifier).collect();
        let mut answers = if identifiers.is_empty() { HashMap::new() } else { (self.0.guard)(&identifiers) };
        let held = |answer: Option<Result<(), String>>| answer.unwrap_or_else(|| Err("nobody can tell whether it is under a legal hold".into())).err();
        identifiers.into_iter().filter_map(|identifier| Some((identifier, held(answers.remove(&identifier)).or_else(|| self.in_use(identifier))?))).collect()
    }

    /// Deletes what the rule names, or with `is_dry_run` only tells it: `{dry_run, goes: [{uuid, bytes, unused_seconds, by}], bytes, stays:
    /// [{…, reason}]}`. `by` is `age` or `size`. `goes` is what went, or what would go.
    pub fn expire(&self, rule: Rule, is_dry_run: bool) -> Result<Value, String> {
        if rule == Rule::default() {
            return Err("days or bytes is needed: how long it was not used, or how much may stay".into());
        }
        let (contents, now) = (self.0.cache.contents(), SystemTime::now());
        let mut reasons = self.reasons_to_stay(&contents);
        let (mut goes, mut stays) = rule.names(contents, now, |key| reasons.contains_key(&key.identifier));
        if !is_dry_run {
            let (gone, used) = goes.into_iter().partition(|named| match self.delete_unless_used(&named.key) {
                Ok(()) => true,
                Err(reason) => reasons.insert(named.key.identifier, reason).is_some_and(|_| false),
            });
            goes = gone;
            stays.extend::<Vec<Named>>(used);
        }
        let stays: Vec<Value> = stays.iter().map(|named| {
            let mut line = describe(named, now);
            line["reason"] = json!(reasons.get(&named.key.identifier));
            line
        }).collect();
        Ok(json!({"dry_run": is_dry_run, "goes": goes.iter().map(|named| describe(named, now)).collect::<Vec<_>>(), "bytes": goes.iter().map(|named| named.size).sum::<u64>(), "stays": stays}))
    }

    /// Deletes a recording from the cache, unless somebody began to use it since it was looked at. No reader and no job can begin
    /// before it is gone.
    fn delete_unless_used(&self, key: &Key) -> Result<(), String> {
        let state = self.state();
        if state.is_busy_with(key.identifier) {
            return Err("it is being made".into());
        }
        if self.0.is_read(key.identifier) {
            return Err("somebody reads it now".into());
        }
        self.0.cache.delete(key);
        Ok(())
    }

    /// Stops all work and empties the cache, but for what has to stay. Gives that: `[{uuid, reason}]`.
    pub fn clear(&self) -> Vec<Value> {
        self.stop_all();
        let contents = self.0.cache.contents();
        let mut reasons = self.reasons_to_stay(&contents);
        for (key, ..) in contents {
            if let hash_map::Entry::Vacant(place) = reasons.entry(key.identifier) {
                if let Err(reason) = self.delete_unless_used(&key) {
                    place.insert(reason);
                }
            }
        }
        reasons.into_iter().map(|(identifier, reason)| json!({"uuid": identifier.to_string(), "reason": reason})).collect()
    }

    /// Does what the owner has set: what was not used for `Settings::expire_days` goes. None: nothing is set, and nothing goes.
    pub fn expire_by_itself(&self) -> Option<Value> {
        let days = self.0.settings.expire_days?;
        self.expire(Rule { unused_for: Some(days_of(days)), most_bytes: None }, false).ok()
    }
}

pub fn days_of(days: u64) -> Duration {
    Duration::from_secs(days.saturating_mul(24 * 3600))
}

#[cfg(test)]
#[path = "expiry_tests.rs"]
mod tests;
