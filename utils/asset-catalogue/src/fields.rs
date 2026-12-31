// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tier of every field of every data type (WardBeckSystems/WBSps.ca-Site-building-tools#161).
//!
//! Each data type lists all its fields in `Entry::FIELDS`, with what is inside them. A field inside another is never lower
//! than the one around it: everything in `formats` is technical, whatever it is called. An edit is checked by the fields
//! that it changes, not by the data type alone: a person may move a marker, and may not change its timecode.
//!
//! A field that is in no list counts as the highest tier. So one that somebody forgot is closed and not open, and
//! tests/every_field.rs fails until it is in the list.

use crate::entry::Tier;
use serde_json::{Map, Value};

/// What happens to a field when its value goes down to an asset that was made from this one (#162).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passing {
    /// The descendant gets it.
    Copied,
    /// It is about this file. The descendant does not get it, and keeps its own.
    OwnStays,
    /// The descendant does not get it, and has to have it said anew.
    NeverCopied,
    /// It names something inside this file. A value that has it is not passed on at all.
    BindsToItsFile,
}

/// One field, by its name in the JSON (JavaScript Object Notation) form of a value.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub tier: Tier,
    /// The fields of the structure that it holds, or that each value of its list holds. Empty: a text, a number or a truth value.
    pub inside: &'static [Field],
    /// Only read in the fields of the value itself, not in those inside them.
    pub passing: Passing,
}

const fn field(name: &'static str, tier: Tier) -> Field {
    Field { name, tier, inside: &[], passing: Passing::Copied }
}

pub const fn technical(name: &'static str) -> Field {
    field(name, Tier::Technical)
}

pub const fn descriptive(name: &'static str) -> Field {
    field(name, Tier::Descriptive)
}

pub const fn rights(name: &'static str) -> Field {
    field(name, Tier::Rights)
}

impl Field {
    /// Gives the field with what is inside it.
    pub const fn with(self, inside: &'static [Field]) -> Field {
        Field { inside, ..self }
    }

    pub const fn passing(self, passing: Passing) -> Field {
        Field { passing, ..self }
    }
}

// ── the shapes that many data types share ────────────────────────────────────────────────────────────────────────────

/// `shared::LanguageText`.
pub const TEXT: &[Field] = &[descriptive("language"), descriptive("text")];
/// `shared::Term`.
pub const TERM: &[Field] =
    &[descriptive("label"), descriptive("definition"), descriptive("link"), descriptive("source"), descriptive("namespace"), descriptive("language"), descriptive("thesaurus")];
/// `shared::Dates`.
pub const DATES: &[Field] = &[
    descriptive("year"), descriptive("date"), descriptive("time"), descriptive("start_year"), descriptive("start_date"),
    descriptive("start_time"), descriptive("end_year"), descriptive("end_date"), descriptive("end_time"), descriptive("period"),
];
/// `people::Name`.
pub const NAME: &[Field] = &[descriptive("language"), descriptive("text"), descriptive("type").with(TERM)];
/// `people::Party`. `agreed` is descriptive: a person who takes the agreement back must not have to wait for a privileged action.
pub const PARTY: &[Field] =
    &[descriptive("who"), descriptive("names").with(NAME), descriptive("type").with(TERM), descriptive("link"), descriptive("roles").with(TERM), descriptive("agreed")];
/// `timeline::Position`. The place of a marker is for everybody. The timecode is what the source had at that place: a wrong
/// one breaks the sync.
pub const POSITION: &[Field] = &[descriptive("sample"), descriptive("sample_rate"), descriptive("duration_samples"), technical("timecode").with(TIMECODE)];
/// `timeline::Timecode`.
const TIMECODE: &[Field] = &[technical("value"), technical("edit_rate"), technical("factor_numerator"), technical("factor_denominator"), technical("drop_frame")];

// ── reading a value by its fields ────────────────────────────────────────────────────────────────────────────────────

/// One text, number or truth value in a value.
#[derive(Debug, PartialEq)]
struct Leaf<'value> {
    tier: Tier,
    path: String,
    value: &'value Value,
}

/// Gives the path of `name` inside `path`.
fn join(path: &str, name: &str) -> String {
    if path.is_empty() { name.into() } else { format!("{path}.{name}") }
}

/// Gives the tier and the inside of the field `name`. One that is not in the list is closed.
fn find(fields: &'static [Field], name: &str, around: Tier) -> (Tier, &'static [Field]) {
    fields.iter().find(|field| field.name == name).map_or((Tier::Rights, &[]), |field| (field.tier.max(around), field.inside))
}

/// Adds every leaf of `value` to `found`, in its order.
fn add_leaves<'value>(value: &'value Value, fields: &'static [Field], around: Tier, path: &str, found: &mut Vec<Leaf<'value>>) {
    match value {
        Value::Object(object) if !object.is_empty() => {
            for (name, value) in object {
                let (tier, inside) = find(fields, name, around);
                add_leaves(value, inside, tier, &join(path, name), found);
            }
        }
        Value::Array(list) if !list.is_empty() => list.iter().for_each(|value| add_leaves(value, fields, around, path, found)),
        _ => found.push(Leaf { tier: around, path: path.into(), value }),
    }
}

/// Gives each tier in which `old` and `new` differ, with the first field that does. None: there is no such value.
pub(crate) fn changed_tiers(fields: &'static [Field], own: Tier, old: Option<&Value>, new: Option<&Value>) -> Vec<(Tier, String)> {
    let leaves = |value: Option<&'_ Value>| {
        let mut found = Vec::new();
        if let Some(value) = value {
            add_leaves(value, fields, own, "", &mut found);
        }
        found.into_iter().map(|leaf| (leaf.tier, leaf.path, leaf.value.clone())).collect::<Vec<_>>()
    };
    let (old, new) = (leaves(old), leaves(new));
    let of_tier = |tier: Tier| {
        let one = |leaves: &[(Tier, String, Value)]| leaves.iter().filter(|leaf| leaf.0 == tier).cloned().collect::<Vec<_>>();
        let (old, new) = (one(&old), one(&new));
        let place = (0..old.len().max(new.len())).find(|place| old.get(*place) != new.get(*place))?;
        new.get(place).or(old.get(place)).map(|leaf| (tier, leaf.1.clone()))
    };
    Tier::ALL.into_iter().filter_map(of_tier).collect()
}

/// Gives `value` without the fields of `tier`. None: nothing is left.
pub(crate) fn without_tier(value: &Value, fields: &'static [Field], around: Tier, tier: Tier) -> Option<Value> {
    match value {
        Value::Object(object) if !object.is_empty() => {
            let kept: Map<String, Value> = object
                .iter()
                .filter_map(|(name, value)| {
                    let (own, inside) = find(fields, name, around);
                    without_tier(value, inside, own, tier).map(|value| (name.clone(), value))
                })
                .collect();
            (!kept.is_empty()).then_some(Value::Object(kept))
        }
        Value::Array(list) if !list.is_empty() => {
            let kept: Vec<Value> = list.iter().filter_map(|value| without_tier(value, fields, around, tier)).collect();
            (!kept.is_empty()).then_some(Value::Array(kept))
        }
        _ => (around != tier).then(|| value.clone()),
    }
}

/// Gives the path and the tier of every field, also of those that hold others.
pub(crate) fn list(fields: &'static [Field], around: Tier) -> Vec<(String, Tier)> {
    let mut found = Vec::new();
    for field in fields {
        let tier = field.tier.max(around);
        found.push((field.name.to_string(), tier));
        found.extend(list(field.inside, tier).into_iter().map(|(path, tier)| (join(field.name, &path), tier)));
    }
    found
}
