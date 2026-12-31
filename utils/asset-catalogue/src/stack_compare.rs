// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! How two members of a stack lie beside each other, to the sample (WardBeckSystems/WBSps.ca-Site-building-tools#158).
//!
//! It gives the part that both have, or the reason why they cannot be compared. It opens no file: the length, the sample rate
//! and the timecode are those that were read when the file was registered. The player checks the file itself.
//!
//! - **What a person set goes before the timecode.** An offset in the question goes first, then the places in the stack. When only
//!   one of the two has a place, nothing is guessed: it is refused.
//! - **Another length or another start**: the part that both have is compared, and the rest of each is told.
//! - **Another sample rate**: refused. Nothing is converted.

use crate::error::{refused, Error, Result};
use crate::stacks::{form, members, place, role_in, Form, Role, FARTHEST};
use crate::store::{uuid_of, Store};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

const SECONDS_OF_DAY: i64 = 86_400;

/// What says how the two are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlignedBy {
    Timecode,
    /// The places that a person gave both in the stack.
    Place,
    /// The offset in the question.
    Offset,
}

/// The question.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub stack: String,
    pub first: String,
    pub second: String,
    /// The sample of the first one at which the second one starts. It can be negative.
    #[serde(default)]
    pub offset: Option<i64>,
    /// `timecode` or `place`. None: the places when a person set them, else the timecode.
    #[serde(default)]
    pub by: Option<AlignedBy>,
}

/// One of the two, with the part of it that both have.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Side {
    pub uuid: String,
    pub role: Option<Role>,
    pub audio_sha256: Option<String>,
    /// Counted in the recording, both included.
    pub first_sample: i64,
    pub last_sample: i64,
    pub samples: i64,
    pub channels: i64,
    pub samples_of_day: Option<i64>,
    /// The samples of it that are not in the comparison.
    pub left_out_before: i64,
    pub left_out_after: i64,
}

/// The two, aligned: sample `first.first_sample + n` sounds with sample `second.first_sample + n`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub stack: String,
    pub first: Side,
    pub second: Side,
    pub sample_rate: i64,
    pub aligned_by: AlignedBy,
    /// The sample of the first one at which the second one starts.
    pub offset: i64,
    /// The length of the part that both have.
    pub samples: i64,
    /// What a listener should know.
    pub notes: Vec<String>,
}

/// A member with all that the alignment needs.
#[derive(Debug, Clone)]
struct Known {
    uuid: String,
    role: Option<Role>,
    audio_sha256: Option<String>,
    sample_rate: i64,
    channels: i64,
    samples: i64,
    samples_of_day: Option<i64>,
    place: Option<i64>,
}

/// It is there, and cannot be compared.
fn not_possible<Good>(reason: impl Into<String>) -> Result<Good> {
    Err(Error::Conflict(reason.into()))
}

/// Gives the part that both have, in samples of the first one, the end not included. None: they do not meet.
fn meeting(first: &Known, second: &Known, offset: i64) -> Option<(i64, i64)> {
    let (start, end) = (offset.max(0), first.samples.min(offset + second.samples));
    (start < end).then_some((start, end))
}

/// Gives the offset by the timecode of both. A timecode is a time of day: the second one can be on the other side of midnight.
fn by_timecode(first: &Known, second: &Known, notes: &mut Vec<String>) -> Result<i64> {
    let start = |known: &Known| match known.samples_of_day {
        Some(start) => Ok(start),
        None => not_possible(format!("{} has no timecode: put both on the line of the stack, or give an offset", known.uuid)),
    };
    let (first_start, second_start) = (start(first)?, start(second)?);
    if first_start == 0 || second_start == 0 {
        notes.push("a timecode is 00:00:00:00, which a program also writes when it has none: check that both start together".into());
    }
    let direct = second_start - first_start;
    let day = SECONDS_OF_DAY * first.sample_rate;
    let over_midnight = || [direct + day, direct - day].into_iter().find(|offset| meeting(first, second, *offset).is_some());
    if meeting(first, second, direct).is_none() {
        if let Some(offset) = over_midnight() {
            notes.push("one of them goes over midnight".into());
            return Ok(offset);
        }
    }
    Ok(direct)
}

/// Gives the offset by the places of both in the stack. None: neither has one.
fn by_place(first: &Known, second: &Known) -> Result<Option<i64>> {
    match (first.place, second.place) {
        (Some(first), Some(second)) => Ok(Some(second - first)),
        (None, None) => Ok(None),
        (Some(_), None) => not_possible(format!("{} has no place in the stack, and {} has: set both, or compare by the timecode", second.uuid, first.uuid)),
        (None, Some(_)) => not_possible(format!("{} has no place in the stack, and {} has: set both, or compare by the timecode", first.uuid, second.uuid)),
    }
}

fn find_offset(first: &Known, second: &Known, pair: &Pair, notes: &mut Vec<String>) -> Result<(AlignedBy, i64)> {
    match (pair.offset, pair.by) {
        (Some(offset), None | Some(AlignedBy::Offset)) if (-FARTHEST..=FARTHEST).contains(&offset) => Ok((AlignedBy::Offset, offset)),
        (Some(_), None | Some(AlignedBy::Offset)) => refused(format!("an offset is from -{FARTHEST} to {FARTHEST} samples")),
        (Some(_), Some(_)) => refused("give an offset, or what to align by, and not both"),
        (None, Some(AlignedBy::Offset)) => refused("offset is the sample of the first one at which the second one starts"),
        (None, Some(AlignedBy::Timecode)) => Ok((AlignedBy::Timecode, by_timecode(first, second, notes)?)),
        (None, Some(AlignedBy::Place)) => match by_place(first, second)? {
            Some(offset) => Ok((AlignedBy::Place, offset)),
            None => not_possible("neither has a place in the stack"),
        },
        (None, None) => match by_place(first, second)? {
            Some(offset) => Ok((AlignedBy::Place, offset)),
            None => Ok((AlignedBy::Timecode, by_timecode(first, second, notes)?)),
        },
    }
}

fn side(known: &Known, first_sample: i64, count: i64) -> Side {
    Side {
        uuid: known.uuid.clone(),
        role: known.role,
        audio_sha256: known.audio_sha256.clone(),
        first_sample,
        last_sample: first_sample + count - 1,
        samples: known.samples,
        channels: known.channels,
        samples_of_day: known.samples_of_day,
        left_out_before: first_sample,
        left_out_after: known.samples - first_sample - count,
    }
}

fn align(first: &Known, second: &Known, pair: &Pair) -> Result<Comparison> {
    if first.sample_rate != second.sample_rate {
        return not_possible(format!(
            "{} has {} samples a second and {} has {}: sample rates are not converted. Compare copies of one sample rate",
            first.uuid, first.sample_rate, second.uuid, second.sample_rate
        ));
    }
    let mut notes = Vec::new();
    let (aligned_by, offset) = find_offset(first, second, pair, &mut notes)?;
    let Some((start, end)) = meeting(first, second, offset) else {
        let gap = if offset > 0 { offset - first.samples } else { -(offset + second.samples) };
        return not_possible(format!("they have no part in common: {gap} samples lie between the end of one and the start of the other"));
    };
    let count = end - start;
    if first.channels != second.channels {
        notes.push(format!("the first has {} channels and the second {}: one channel is heard on both sides, and that alone can sound different", first.channels, second.channels));
    }
    if count < first.samples.max(second.samples) {
        notes.push("only the part that both have is compared".into());
    }
    Ok(Comparison { stack: pair.stack.clone(), first: side(first, start, count), second: side(second, start - offset, count), sample_rate: first.sample_rate, aligned_by, offset, samples: count, notes })
}

/// Reads a member with its form. What its file did not say is a refusal: a length is not guessed.
fn known(transaction: &Transaction, stack: &str, uuid: &str) -> Result<Known> {
    let uuid = uuid_of(uuid)?;
    let Some((_, _, relation)) = members(transaction, stack)?.into_iter().find(|(_, member, _)| *member == uuid) else {
        return Err(Error::NotFound(format!("{uuid} is not in this stack")));
    };
    let audio_sha256 = transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?;
    let Some(Form { sample_rate: Some(sample_rate), channels: Some(channels), samples: Some(samples), samples_of_day }) = form(transaction, &uuid)? else {
        return not_possible(format!("the catalogue does not know the length of {uuid}: register its WAVE file by its path"));
    };
    if !(1..=FARTHEST).contains(&samples) {
        return not_possible(format!("{uuid} has {samples} samples, and that cannot be compared"));
    }
    // A header can have any number there.
    let samples_of_day = samples_of_day.filter(|start| *start < SECONDS_OF_DAY * sample_rate);
    let place = place(transaction, stack, &uuid)?;
    Ok(Known { role: role_in(&relation), audio_sha256, sample_rate, channels, samples, samples_of_day, place, uuid })
}

impl Store {
    /// Aligns two members of a stack. `Error::Conflict`: they are there and cannot be compared, with the reason.
    pub fn compare_in_stack(&self, pair: &Pair) -> Result<Comparison> {
        let stack = uuid_of(&pair.stack)?;
        self.read(|transaction| {
            if !crate::stacks::is_stack(transaction, &stack)? {
                return Err(Error::NotFound(format!("{stack}: no such stack")));
            }
            let (first, second) = (known(transaction, &stack, &pair.first)?, known(transaction, &stack, &pair.second)?);
            if first.uuid == second.uuid {
                return refused("name two members, not one two times");
            }
            align(&first, &second, &Pair { stack: stack.clone(), ..pair.clone() })
        })
    }
}

#[cfg(test)]
#[path = "stack_compare_tests.rs"]
mod tests;
