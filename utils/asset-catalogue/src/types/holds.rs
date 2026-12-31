// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Holds: a legal hold on an asset (WardBeckSystems/WBSps.ca-Site-building-tools#153). While one is active, nothing in the Tap
//! deletes, moves or replaces what it covers. ../holds.rs has what it covers and the question that comes before a deletion.
//!
//! A hold is two values that stay: one when it is placed, one when it is lifted. An asset can have more than one hold, each with
//! a UUID (Universally Unique Identifier) of its own: two matters can need the same recording, and the end of one is not
//! the end of the other.
//!
//! It is not in EBUCore, and it goes into no document and no file.

use crate::entry::{Entry, EntryRow, Tier};
use crate::error::{refused, Result};
use crate::fields::{rights, Field};
use crate::shared::{check_text, LanguageText};
use crate::types::relations::AssetUuid;
use crate::xml::Element;
use roxmltree::Node;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// What happened to a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Happened {
    Placed,
    Lifted,
}

impl Happened {
    fn name(self) -> &'static str {
        if self == Happened::Placed { "placed" } else { "lifted" }
    }
}

/// One event of a hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldEvent {
    /// The UUID of the hold.
    pub hold: AssetUuid,
    pub event: Happened,
    pub why: String,
}

/// Gives the asset of the hold when it has this event.
fn asset_with(connection: &Connection, hold: &str, event: Happened) -> Result<Option<String>> {
    let sql = "SELECT asset_uuid FROM hold_event JOIN entry USING (entry_id) WHERE hold_uuid = ?1 AND event = ?2";
    Ok(connection.query_row(sql, (hold, event.name()), |row| row.get(0)).optional()?)
}

impl Entry for HoldEvent {
    const NAME: &'static str = "holds";
    const TIER: Tier = Tier::Rights;
    const FIELDS: &'static [Field] = &[rights("hold"), rights("event"), rights("why")];
    const ELEMENTS: &'static [&'static str] = &[];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/holds/1.sql")];

    fn check(&self) -> std::result::Result<(), String> {
        check_text("why", &self.why)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO hold_event (entry_id, hold_uuid, event, why) VALUES (?1, ?2, ?3, ?4)", (row.entry, self.hold.as_str(), self.event.name(), &self.why)).map(|_| ())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<HoldEvent> {
        row.connection.query_row("SELECT hold_uuid, event = 'placed', why FROM hold_event WHERE entry_id = ?1", [row.entry], |columns| {
            let hold = AssetUuid::try_from(columns.get::<_, String>(0)?).map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(HoldEvent { hold, event: if columns.get(1)? { Happened::Placed } else { Happened::Lifted }, why: columns.get(2)? })
        })
    }

    fn check_beside(&self, connection: &Connection, asset: &str) -> Result<()> {
        let hold = self.hold.as_str();
        let (placed, lifted) = (asset_with(connection, hold, Happened::Placed)?, asset_with(connection, hold, Happened::Lifted)?);
        match self.event {
            Happened::Placed if placed.is_some() => refused(format!("the hold {hold} is there already")),
            Happened::Lifted if placed.as_deref() != Some(asset) => refused(format!("the asset has no hold {hold}")),
            Happened::Lifted if lifted.is_some() => refused(format!("the hold {hold} was lifted before")),
            _ => Ok(()),
        }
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

    fn from_xml(_node: Node, _not_read: &mut Vec<String>) -> std::result::Result<HoldEvent, String> {
        Err("a hold is never taken from a document".into())
    }
}
