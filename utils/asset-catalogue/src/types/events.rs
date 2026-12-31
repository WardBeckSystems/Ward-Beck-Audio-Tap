// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Events and actions: the EBUCore elements `event` and `action` (EBU (European Broadcasting Union) Tech 3293 §3.28,
//! WardBeckSystems/WBSps.ca-Site-building-tools#190). The element `emotion` is out of scope.
//!
//! An event is something that happened: a cue, a tally, a mark of the operator. An action is what a person did. EBUCore gives
//! a time to an action and only dates to an event, so an event at a position is in a `part` that starts there
//! (timeline.rs).

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY, POSITION, TERM, TEXT};
use crate::shared::{check_link, check_optional, is_date, read_link, LanguageText, Term};
use crate::timeline::{self, Position};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, tell_others, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// Which of the two elements it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Event,
    Action,
}

/// One event or one action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub kind: Kind,
    /// What kind of event it is: `cue`, `tally`, `operator mark`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<Term>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<LanguageText>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub descriptions: Vec<LanguageText>,
    /// The identifier of the event, as a link: EBUCore eventId.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Where it is on the timeline of the asset. An action always has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    /// Who did it. Only an action has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Party>,
}

impl Event {
    /// Checks that an event and an action have only what their element has.
    fn check_kind(&self) -> Result<(), String> {
        if self.kind == Kind::Event {
            let named = self.event_type.is_some() || !self.names.is_empty() || !self.descriptions.is_empty();
            return match (&self.agent, named) {
                (Some(_), _) => Err("only an action has a person".into()),
                (None, false) => Err("an event needs a type, a name or a description".into()),
                (None, true) => Ok(()),
            };
        }
        let of_event = [&self.identifier, &self.start_date, &self.end_date, &self.note].iter().any(|field| field.is_some());
        if of_event || !self.names.is_empty() || !self.descriptions.is_empty() {
            Err("an action has only a type, a position and a person".into())
        } else if self.event_type.is_none() || self.position.is_none() {
            Err("an action needs a type and a position".into())
        } else {
            Ok(())
        }
    }
}

impl Entry for Event {
    const NAME: &'static str = "events";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("type").with(TERM), descriptive("names").with(TEXT),
        descriptive("descriptions").with(TEXT), descriptive("identifier"), descriptive("start_date"), descriptive("end_date"),
        descriptive("note"), descriptive("position").with(POSITION), descriptive("agent").with(PARTY),
    ];
    /// `part` too: an event at a position is in one.
    const ELEMENTS: &'static [&'static str] = &["event", "action", "part"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/events/1.sql")];

    fn check(&self) -> Result<(), String> {
        self.check_kind()?;
        Term::check("the type", &self.event_type)?;
        for (what, texts) in [("a name", &self.names), ("a description", &self.descriptions)] {
            if !texts.is_empty() {
                LanguageText::check_list(what, texts)?;
            }
        }
        check_link("the identifier", &self.identifier)?;
        if let Some(date) = [&self.start_date, &self.end_date].into_iter().flatten().find(|date| !is_date(date)) {
            return Err(format!("{date:?} is not a date such as 2026-12-30"));
        }
        // The day without its zone compares as text.
        if self.start_date.as_ref().zip(self.end_date.as_ref()).is_some_and(|(start, end)| start[..10] > end[..10]) {
            return Err("the event ends before it starts".into());
        }
        check_optional("the note", &self.note)?;
        self.position.as_ref().map_or(Ok(()), Position::check)?;
        Party::check_optional("the person or organisation", &self.agent)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let kind = if self.kind == Kind::Event { "event" } else { "action" };
        let sql = "INSERT INTO event (entry_id, kind, identifier, start_date, end_date, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        row.connection.execute(sql, (row.entry, kind, &self.identifier, &self.start_date, &self.end_date, &self.note))?;
        Position::save(&self.position, row, "event")?;
        Party::save(row, "agent", &self.agent)?;
        row.save_texts("name", &self.names)?;
        row.save_texts("description", &self.descriptions)?;
        row.save_term("type", &self.event_type)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Event> {
        let (event_type, names, descriptions) = (row.load_term("type")?, row.load_texts("name")?, row.load_texts("description")?);
        let (position, agent) = (Position::load(row, "event")?, Party::load(row, "agent")?);
        row.connection.query_row("SELECT kind = 'event', identifier, start_date, end_date, note FROM event WHERE entry_id = ?1", [row.entry], |columns| {
            let kind = if columns.get(0)? { Kind::Event } else { Kind::Action };
            Ok(Event { kind, event_type, names, descriptions, identifier: columns.get(1)?, start_date: columns.get(2)?, end_date: columns.get(3)?, note: columns.get(4)?, position, agent })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = [self.names.as_slice(), &self.descriptions].concat();
        lines.extend(Term::search_line(&self.event_type));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines.extend(self.agent.iter().flat_map(Party::search_lines));
        lines
    }

    fn to_xml(&self) -> Element {
        if self.kind == Kind::Action {
            let element = Term::to_xml(&self.event_type, "type", Element::new("ebucore:action")).child(Party::related_agent(&self.agent));
            // `check` refuses an action with no position.
            let Some(position) = &self.position else { return element };
            return position.hold(element.child(position.start("ebucore:timestamp")));
        }
        let mut element = Term::to_xml(&self.event_type, "type", Element::new("ebucore:event"))
            .attribute("eventId", self.identifier.as_ref())
            .attribute("start", self.start_date.as_ref())
            .attribute("end", self.end_date.as_ref())
            .attribute("note", self.note.as_ref());
        for (name, texts) in [("ebucore:name", &self.names), ("ebucore:description", &self.descriptions)] {
            element = texts.iter().fold(element, |element, text| element.child(text.to_xml(name)));
        }
        match &self.position {
            Some(position) => position.hold_range(element),
            None => element,
        }
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        timeline::find(core, &["event", "action"])
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Event, String> {
        let kind = if node.tag_name().name() == "event" { Kind::Event } else { Kind::Action };
        match kind {
            Kind::Event => tell_others(node, "event", &["type*", "name", "description", "eventId", "start", "end", "note"], not_read),
            Kind::Action => tell_others(node, "action", &["type*", "relatedAgent", "timestamp"], not_read),
        }
        let texts = |name| children_named(node, name).filter_map(LanguageText::from_xml).collect();
        let timestamp = children_named(node, "timestamp").next();
        Ok(Event {
            kind,
            event_type: Term::from_xml(node, "type"),
            names: texts("name"),
            descriptions: texts("description"),
            identifier: read_link(node, "eventId", not_read),
            start_date: attribute_of(node, "start"),
            end_date: attribute_of(node, "end"),
            note: attribute_of(node, "note"),
            position: Position::read(node, timestamp, None, not_read)?,
            agent: Party::read_beside(node, "relatedAgent", not_read),
        })
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
