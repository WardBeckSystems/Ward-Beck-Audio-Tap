// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Version stacks: the takes, mixes, stems and masters of one work under one record
//! (WardBeckSystems/WBSps.ca-Site-building-tools#158).
//!
//! The record is an asset of its own, with no file. Its members are its relations `hasVersion` (types/relations.rs), each with
//! its running order number, its role as the type, and its note. So the lineage graph, the search and the EBUCore document
//! have them with no second list. What a relation cannot say is in the tables of this file: which member is the current one,
//! and where a person put a member on the common line.
//!
//! - **A stack changes no file, and no member.** The stack declares each relation. A member would put it into the write-back
//!   queue, and an export file of it would be written again.
//! - A recording is in one stack at most, and a stack is in none.
//! - Everything is done by a person. stack_proposals.rs only proposes.

use crate::entry::{Entry, EntryRow, Tier};
use crate::error::{refused, Error, Result};
use crate::fields::{descriptive, list, Field, TEXT};
use crate::lineage::edges;
use crate::shared::{check_optional, LanguageText, Term};
use crate::store::{add, changed, check_edit, data_type_of, remove_entry, role_of, uuid_of, values, Edit, Store};
use crate::types::relations::{AssetUuid, Relation, Side, Target};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use uuid::Uuid;

/// The tables of this file.
pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/stacks/1.sql")];
/// The relation of a stack to its member.
const MEMBER_RELATION: &str = "hasVersion";
/// The tier of every field of a stack (#161): a person at a page may make, change and end one. Each member is also a relation of the
/// stack, and is checked as one. `place` is a field of each member in the answers, and `place_in_stack` sets it.
const FIELDS: &[Field] = &[
    descriptive("uuid"), descriptive("title").with(TEXT), descriptive("current"), descriptive("note"),
    descriptive("members").with(&[descriptive("uuid"), descriptive("role"), descriptive("note"), descriptive("place")]),
];

/// Gives the path and the tier of every field of a stack.
pub fn fields_of_a_stack() -> Vec<(String, Tier)> {
    list(FIELDS, Tier::Descriptive)
}

/// The most members of one stack.
pub(crate) const MOST_MEMBERS: usize = 500;
/// The most stacks in one answer.
const MOST_LISTED: u32 = 200;
/// The farthest place on the line of a stack, in samples: more than a year at 384 kilohertz.
pub(crate) const FARTHEST: i64 = 1 << 44;

/// What a member is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Take,
    Mix,
    Stem,
    Master,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Take => "take",
            Role::Mix => "mix",
            Role::Stem => "stem",
            Role::Master => "master",
        }
    }

    /// Reads the type of a relation. None: it is another word, or there is none.
    fn of(term: &Option<Term>) -> Option<Role> {
        let label = term.as_ref()?.label.as_deref()?;
        [Role::Take, Role::Mix, Role::Stem, Role::Master].into_iter().find(|role| role.name() == label)
    }
}

/// One member, as a person gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub uuid: AssetUuid,
    pub role: Role,
    #[serde(default)]
    pub note: Option<String>,
}

/// A whole stack, as a person gives it. What was there before and is not in it is gone.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    /// The stack that is changed, or an asset with no file that becomes one. None: a new one.
    #[serde(default)]
    pub uuid: Option<AssetUuid>,
    /// The main title of a new stack. Afterwards it is a value of the asset like every other title.
    #[serde(default)]
    pub title: Option<LanguageText>,
    /// In their order.
    pub members: Vec<Member>,
    #[serde(default)]
    pub current: Option<AssetUuid>,
    #[serde(default)]
    pub note: Option<String>,
}

/// What the file of a member says of its form, as it was read when the file was registered.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Form {
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    /// The length.
    pub samples: Option<i64>,
    /// The timecode of the first sample: samples since midnight. None: the file does not say it.
    pub samples_of_day: Option<i64>,
}

/// Gives the form of the asset. None: no file of it was read, or it is of a kind that is not read.
pub(crate) fn form(connection: &Connection, uuid: &str) -> Result<Option<Form>> {
    let sql = "SELECT sampling_rate, channels, iif(duration_rate = sampling_rate, duration_units, NULL), iif(start_rate = sampling_rate, start_units, NULL)
               FROM technical_format JOIN entry USING (entry_id) JOIN value_source USING (source_id) WHERE asset_uuid = ?1 AND kind = 'file' ORDER BY position LIMIT 1";
    let read = |row: &rusqlite::Row| Ok(Form { sample_rate: row.get(0)?, channels: row.get(1)?, samples: row.get(2)?, samples_of_day: row.get(3)? });
    Ok(connection.query_row(sql, [uuid], read).optional()?)
}

pub(crate) fn is_stack(connection: &Connection, uuid: &str) -> Result<bool> {
    Ok(connection.query_row("SELECT count(*) FROM stack WHERE asset_uuid = ?1", [uuid], |row| row.get(0))?)
}

fn check_stack(connection: &Connection, uuid: &str) -> Result<()> {
    if is_stack(connection, uuid)? { Ok(()) } else { Err(Error::NotFound(format!("{uuid}: no such stack"))) }
}

/// Gives the stacks that have the asset in them. An asset that says itself that it is a version of a stack counts too.
pub(crate) fn stacks_of(connection: &Connection, uuid: &str) -> Result<Vec<String>> {
    let mut stacks = Vec::new();
    for edge in edges(connection, uuid)? {
        if edge.meaning.pair == "version" && edge.side() == Side::Above && is_stack(connection, &edge.other)? {
            stacks.push(edge.other);
        }
    }
    Ok(stacks)
}

/// Gives the relations of the stack to its members, with their entries, in the order of the stack.
pub(crate) fn members(connection: &Connection, stack: &str) -> Result<Vec<(i64, String, Relation)>> {
    let mut statement = connection.prepare(
        "SELECT entry_id FROM entry JOIN relation USING (entry_id) WHERE asset_uuid = ?1 AND relation.name = ?2 AND target_uuid IS NOT NULL
         ORDER BY running_order_number IS NULL, running_order_number, position",
    )?;
    let entries: Vec<i64> = statement.query_map((stack, MEMBER_RELATION), |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut members = Vec::new();
    for entry in entries {
        let relation = Relation::load(&EntryRow { connection, entry })?;
        if let Target::Asset(uuid) = &relation.target {
            members.push((entry, uuid.as_str().to_string(), relation));
        }
    }
    Ok(members)
}

pub(crate) fn role_in(relation: &Relation) -> Option<Role> {
    Role::of(&relation.relation_type)
}

/// Gives where a person put the member on the line of the stack. None: nobody did.
pub(crate) fn place(connection: &Connection, stack: &str, member: &str) -> Result<Option<i64>> {
    Ok(connection.query_row("SELECT sample FROM stack_place WHERE stack_uuid = ?1 AND member_uuid = ?2", (stack, member), |row| row.get(0)).optional()?)
}

/// Gives the values of one data type, without their sources.
fn plain_values(connection: &Connection, uuid: &str, data_type: &str) -> Result<Vec<Value>> {
    Ok(values(connection, uuid, data_type_of(data_type)?)?.into_iter().map(|kept| kept.value).collect())
}

/// Gives a stack as JSON (JavaScript Object Notation).
fn read_stack(transaction: &Transaction, uuid: &str) -> Result<Value> {
    check_stack(transaction, uuid)?;
    let sql = "SELECT current_uuid, note, revision, changed_at FROM stack JOIN asset ON uuid = asset_uuid WHERE asset_uuid = ?1";
    let (current, note, revision, changed_at): (Option<String>, Option<String>, i64, String) = transaction.query_row(sql, [uuid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
    let own = members(transaction, uuid)?;
    // The relations can be edited as values of the asset too: then the current one may be gone.
    let current = current.filter(|current| own.iter().any(|(_, member, _)| member == current));
    let mut listed = Vec::new();
    for (_, member, relation) in &own {
        listed.push(json!({
            "uuid": member, "role": role_in(relation), "note": relation.note, "place": place(transaction, uuid, member)?,
            "is_current": current.as_ref() == Some(member), "form": form(transaction, member)?,
            "titles": plain_values(transaction, member, "titles")?, "versions": plain_values(transaction, member, "versions")?,
        }));
    }
    let says_so = edges(transaction, uuid)?.into_iter().filter(|edge| !edge.own && edge.meaning.pair == "version" && edge.side() == Side::Below).map(|edge| edge.other);
    Ok(json!({
        "uuid": uuid, "revision": revision, "changed_at": changed_at, "titles": plain_values(transaction, uuid, "titles")?, "note": note, "current": current,
        "members": listed, "declared_by_themselves": says_so.collect::<Vec<_>>(),
    }))
}

/// Gives the asset that is to hold the stack: the one that was named, or a new one.
fn holder(transaction: &Transaction, stack: &Stack, edit: &Edit) -> Result<String> {
    let Some(uuid) = stack.uuid.as_ref().map(AssetUuid::as_str) else {
        let uuid = Uuid::now_v7().to_string();
        let now = crate::store::NOW;
        transaction.execute(&format!("INSERT INTO asset (uuid, role, registered_at, changed_at) VALUES (?1, 'archived', {now}, {now})"), [&uuid])?;
        if let Some(title) = &stack.title {
            add(transaction, &uuid, data_type_of("titles")?, &json!({"kind": "main", "texts": [title]}), edit)?;
        }
        return Ok(uuid);
    };
    if stack.title.is_some() {
        return refused("title is for a new stack: change the title of this one as a value of the asset");
    }
    role_of(transaction, uuid)?;
    let has_file: bool = transaction.query_row("SELECT count(*) > 0 FROM asset_file WHERE asset_uuid = ?1", [uuid], |row| row.get(0))?;
    if has_file {
        return refused(format!("{uuid} is a recording with a file: a stack is a record of its own"));
    }
    // An asset that becomes a stack keeps what somebody declared of it before.
    if !is_stack(transaction, uuid)? {
        if let Some((_, version, _)) = members(transaction, uuid)?.into_iter().find(|(_, version, _)| !stack.members.iter().any(|member| member.uuid.as_str() == version)) {
            return refused(format!("{uuid} has the version {version} already: name it as a member, or remove that relation"));
        }
    }
    Ok(uuid.to_string())
}

/// Checks the list of members against itself and against the other stacks.
fn check_members(transaction: &Transaction, uuid: &str, stack: &Stack) -> Result<()> {
    if stack.members.is_empty() || stack.members.len() > MOST_MEMBERS {
        return refused(format!("a stack has 1 … {MOST_MEMBERS} members"));
    }
    check_optional("the note", &stack.note).map_err(Error::Refused)?;
    let mut seen = HashSet::new();
    for member in stack.members.iter().map(|member| member.uuid.as_str()) {
        if !seen.insert(member) {
            return refused(format!("{member} is in the list two times"));
        }
        role_of(transaction, member)?;
        if member == uuid || is_stack(transaction, member)? {
            return refused(format!("{member} is a stack, and a stack has no stack in it"));
        }
        if let Some(other) = stacks_of(transaction, member)?.into_iter().find(|other| other != uuid) {
            return refused(format!("{member} is in the stack {other} already"));
        }
    }
    match &stack.current {
        Some(current) if !seen.contains(current.as_str()) => refused(format!("the current one, {}, is not a member", current.as_str())),
        _ => Ok(()),
    }
}

/// Brings the relations of the stack to its new members. A relation that stays the same keeps its source.
fn save_members(transaction: &Transaction, uuid: &str, stack: &Stack, edit: &Edit) -> Result<()> {
    let relation = |(number, member): (i64, &Member)| Relation {
        relation: MEMBER_RELATION.into(),
        target: Target::Asset(member.uuid.clone()),
        relation_type: Some(Term { label: Some(member.role.name().into()), ..Term::default() }),
        running_order_number: Some(number),
        total_number_of_group_members: None,
        ordered_group: None,
        note: member.note.clone(),
    };
    let wanted: Vec<Relation> = (1..).zip(&stack.members).map(relation).collect();
    let before = members(transaction, uuid)?;
    for (entry, _, _) in before.iter().filter(|(_, _, relation)| !wanted.contains(relation)) {
        remove_entry(transaction, uuid, data_type_of(Relation::NAME)?, *entry, edit)?;
    }
    for relation in wanted.iter().filter(|relation| !before.iter().any(|(_, _, kept)| kept == *relation)) {
        add(transaction, uuid, data_type_of(Relation::NAME)?, &json!(relation), edit)?;
    }
    let mut statement = transaction.prepare("DELETE FROM stack_place WHERE stack_uuid = ?1 AND member_uuid = ?2")?;
    for (_, member, _) in before.iter().filter(|(_, member, _)| !stack.members.iter().any(|kept| kept.uuid.as_str() == member)) {
        statement.execute((uuid, member))?;
    }
    Ok(())
}

impl Store {
    /// Makes a stack, or puts `stack` in the place of what it was. Gives the stack after it.
    ///
    /// `edit.revision` is that of the stack: an edit of an older one is a conflict.
    pub fn save_stack(&self, stack: &Stack, edit: &Edit) -> Result<Value> {
        self.write(|transaction| {
            let uuid = holder(transaction, stack, edit)?;
            check_edit(transaction, &uuid, data_type_of(Relation::NAME)?, edit)?;
            check_members(transaction, &uuid, stack)?;
            let sql = "INSERT INTO stack VALUES (?1, ?2, ?3) ON CONFLICT (asset_uuid) DO UPDATE SET current_uuid = excluded.current_uuid, note = excluded.note";
            transaction.execute(sql, (&uuid, stack.current.as_ref().map(AssetUuid::as_str), &stack.note))?;
            save_members(transaction, &uuid, stack, edit)?;
            changed(transaction, &uuid)?;
            read_stack(transaction, &uuid)
        })
    }

    /// Ends a stack. Its members stay as they are, and so does its asset, with its title and its other values.
    pub fn end_stack(&self, uuid: &str, edit: &Edit) -> Result<()> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            check_stack(transaction, &uuid)?;
            check_edit(transaction, &uuid, data_type_of(Relation::NAME)?, edit)?;
            for (entry, _, _) in members(transaction, &uuid)? {
                remove_entry(transaction, &uuid, data_type_of(Relation::NAME)?, entry, edit)?;
            }
            transaction.execute("DELETE FROM stack WHERE asset_uuid = ?1", [&uuid])?;
            changed(transaction, &uuid)
        })
    }

    /// Puts the first sample of a member at `sample` of the common line of the stack. None: the place is taken away.
    ///
    /// Two members that have a place are compared by them. Only the difference counts, so any member can be the zero.
    pub fn place_in_stack(&self, uuid: &str, member: &str, sample: Option<i64>, edit: &Edit) -> Result<Value> {
        let (uuid, member) = (uuid_of(uuid)?, uuid_of(member)?);
        if sample.is_some_and(|sample| !(-FARTHEST..=FARTHEST).contains(&sample)) {
            return refused(format!("a place is from -{FARTHEST} to {FARTHEST} samples"));
        }
        self.write(|transaction| {
            check_stack(transaction, &uuid)?;
            check_edit(transaction, &uuid, data_type_of(Relation::NAME)?, edit)?;
            if !members(transaction, &uuid)?.iter().any(|(_, known, _)| *known == member) {
                return Err(Error::NotFound(format!("{member} is not in this stack")));
            }
            match sample {
                Some(sample) => transaction.execute("INSERT INTO stack_place VALUES (?1, ?2, ?3) ON CONFLICT (stack_uuid, member_uuid) DO UPDATE SET sample = excluded.sample", (&uuid, &member, sample))?,
                None => transaction.execute("DELETE FROM stack_place WHERE stack_uuid = ?1 AND member_uuid = ?2", (&uuid, &member))?,
            };
            changed(transaction, &uuid)?;
            read_stack(transaction, &uuid)
        })
    }

    pub fn stack(&self, uuid: &str) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| read_stack(transaction, &uuid))
    }

    /// Gives the stacks that have this recording in them: one, or none. More than one only when a recording says so itself.
    pub fn stacks_with(&self, member: &str) -> Result<Value> {
        let member = uuid_of(member)?;
        self.read(|transaction| {
            role_of(transaction, &member)?;
            let stacks = stacks_of(transaction, &member)?;
            Ok(Value::Array(stacks.iter().map(|uuid| read_stack(transaction, uuid)).collect::<Result<_>>()?))
        })
    }

    /// Gives the stacks, the last changed one first: `limit` of them after the first `offset`.
    pub fn stacks(&self, offset: u32, limit: u32) -> Result<Value> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT asset_uuid FROM stack JOIN asset ON uuid = asset_uuid ORDER BY changed_at DESC, asset_uuid LIMIT ?1 OFFSET ?2")?;
            let uuids: Vec<String> = statement.query_map((limit.min(MOST_LISTED), offset), |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(Value::Array(uuids.iter().map(|uuid| read_stack(transaction, uuid)).collect::<Result<_>>()?))
        })
    }
}

#[cfg(test)]
#[path = "stacks_tests.rs"]
mod tests;
