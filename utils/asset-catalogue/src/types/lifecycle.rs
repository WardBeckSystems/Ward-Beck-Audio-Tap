// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The states of an asset in its life (WardBeckSystems/WBSps.ca-Site-building-tools#153): ingested, in a cut, approved, purge
//! candidate, archived.
//!
//! Each change is a value that stays, so the values are the history: who (the source of the entry), when, and why. The last
//! one is the state now. An asset with none has no state: nobody declared one, and it can become everything that an ingested
//! asset can. A legal hold is not a state (holds.rs): when it is lifted, the asset is in the state that it had.
//!
//! It is not in EBUCore, and it goes into no document and no file.

use crate::entry::{Entry, EntryRow, Tier};
use crate::error::{refused, Result};
use crate::fields::{rights, Field};
use crate::holds::covering;
use crate::shared::{check_text, LanguageText};
use crate::xml::Element;
use roxmltree::Node;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// A state of an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ingested,
    /// Somebody uses it in an edit.
    InCut,
    Approved,
    /// A person can delete it. This is only a list: no part of the Tap deletes a recording.
    PurgeCandidate,
    /// Kept as it is: nothing is written into its files any more.
    Archived,
}

impl State {
    pub const EVERY: [State; 5] = [State::Ingested, State::InCut, State::Approved, State::PurgeCandidate, State::Archived];

    pub fn name(self) -> &'static str {
        match self {
            State::Ingested => "ingested",
            State::InCut => "in_cut",
            State::Approved => "approved",
            State::PurgeCandidate => "purge_candidate",
            State::Archived => "archived",
        }
    }

    pub fn of(name: &str) -> Option<State> {
        State::EVERY.into_iter().find(|state| state.name() == name)
    }

    /// Gives the states that can come after this one. What is used in a cut, or approved, does not become a purge candidate in
    /// one step: a person first takes it back or archives it.
    pub fn may_become(self) -> &'static [State] {
        match self {
            State::Ingested => &[State::InCut, State::Approved, State::Archived, State::PurgeCandidate],
            State::InCut => &[State::Ingested, State::Approved],
            State::Approved => &[State::InCut, State::Archived],
            State::PurgeCandidate => &[State::Ingested, State::Archived],
            State::Archived => &[State::Ingested, State::PurgeCandidate],
        }
    }
}

/// Gives the states that can come after `state`. None: nobody declared one.
pub(crate) fn may_follow(state: Option<State>) -> Vec<State> {
    state.map_or_else(|| State::EVERY.to_vec(), |state| state.may_become().to_vec())
}

/// One change of the state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleChange {
    /// The place in the history, from 1.
    pub number: i64,
    /// The state before. None: nobody had declared one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<State>,
    pub state: State,
    pub why: String,
}

/// Gives the number of the last change of an asset and the state now. None: nobody declared a state.
pub(crate) fn last_change(connection: &Connection, asset: &str) -> Result<Option<(i64, State)>> {
    let sql = "SELECT number, state FROM entry JOIN lifecycle_change USING (entry_id) WHERE asset_uuid = ?1 AND data_type = 'lifecycle' ORDER BY number DESC LIMIT 1";
    Ok(connection.query_row(sql, [asset], |row| Ok((row.get(0)?, state_in(&row.get::<_, String>(1)?)?))).optional()?)
}

/// Reads a state that the database has.
fn state_in(name: &str) -> rusqlite::Result<State> {
    State::of(name).ok_or(rusqlite::Error::InvalidQuery)
}

impl Entry for LifecycleChange {
    const NAME: &'static str = "lifecycle";
    const TIER: Tier = Tier::Rights;
    const FIELDS: &'static [Field] = &[rights("number"), rights("from"), rights("state"), rights("why")];
    const ELEMENTS: &'static [&'static str] = &[];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/lifecycle/1.sql")];

    fn check(&self) -> std::result::Result<(), String> {
        check_text("why", &self.why)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let sql = "INSERT INTO lifecycle_change (entry_id, number, from_state, state, why) VALUES (?1, ?2, ?3, ?4, ?5)";
        row.connection.execute(sql, (row.entry, self.number, self.from.map(State::name), self.state.name(), &self.why)).map(|_| ())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<LifecycleChange> {
        row.connection.query_row("SELECT number, from_state, state, why FROM lifecycle_change WHERE entry_id = ?1", [row.entry], |columns| {
            let from: Option<String> = columns.get(1)?;
            Ok(LifecycleChange { number: columns.get(0)?, from: from.as_deref().map(state_in).transpose()?, state: state_in(&columns.get::<_, String>(2)?)?, why: columns.get(3)? })
        })
    }

    /// The transitions are checked here, so that no other way of adding a value goes around them.
    fn check_beside(&self, connection: &Connection, asset: &str) -> Result<()> {
        let last = last_change(connection, asset)?;
        let (number, state) = (last.map_or(0, |last| last.0), last.map(|last| last.1));
        if (self.number, self.from) != (number + 1, state) {
            return refused("lifecycle: the change does not follow the last one");
        }
        if !may_follow(state).contains(&self.state) {
            let allowed: Vec<_> = may_follow(state).into_iter().map(State::name).collect();
            return refused(format!("the state is {}: it can become {}", state.map_or("not declared", State::name), allowed.join(", ")));
        }
        if self.state == State::PurgeCandidate {
            covering(connection, asset, &[])?.check(asset)?;
        }
        Ok(())
    }

    /// The reasons can have names in them: the search does not have them.
    fn search_lines(&self) -> Vec<LanguageText> {
        Vec::new()
    }

    fn may_leave(&self) -> bool {
        false
    }

    /// Not used, as the value may not leave.
    fn to_xml(&self) -> Element {
        Element::new(Self::NAME)
    }

    fn place(_core: &mut Element, _element: Element) {}

    fn from_xml(_node: Node, _not_read: &mut Vec<String>) -> std::result::Result<LifecycleChange, String> {
        Err("a state is never taken from a document".into())
    }
}
