// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Timed text: the EBUCore element `textLine` (EBU (European Broadcasting Union) Tech 3293 §3.4.8, §3.18 and §3.27,
//! WardBeckSystems/WBSps.ca-Site-building-tools#192).
//!
//! It is text at a position of the timeline: a caption, a note that was made while recording, a review note (#157), a line
//! from speech to text. The type says which. A note with no position is a description of the asset (#175).

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY, POSITION, TERM};
use crate::shared::{check_language, check_link, check_optional, check_text, LanguageText, Term};
use crate::timeline::{self, Position};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, language_of, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// One text at one position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextLine {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub position: Position,
    /// Where the text comes from: `caption`, `review note`, `speech to text`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub line_type: Option<Term>,
    /// Who wrote it, or who speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Party>,
    /// A document on the web with the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// The place of the line among the others: EBUCore has text for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

impl Entry for TextLine {
    const NAME: &'static str = "text_lines";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("text"), descriptive("language"), descriptive("position").with(POSITION), descriptive("type").with(TERM),
        descriptive("agent").with(PARTY), descriptive("link"), descriptive("identifier"), descriptive("order"),
    ];
    /// `part` too: a line with a duration or a timecode is in one.
    const ELEMENTS: &'static [&'static str] = &["textLine", "part"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/text_lines/1.sql")];

    fn check(&self) -> Result<(), String> {
        check_text("the text", &self.text)?;
        check_language(&self.language)?;
        self.position.check()?;
        Term::check("the type", &self.line_type)?;
        Party::check_optional("the person or organisation", &self.agent)?;
        check_link("the link", &self.link)?;
        check_optional("the identifier", &self.identifier)?;
        check_optional("the order", &self.order)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let sql = "INSERT INTO text_line (entry_id, language, content, link, identifier, reading_order) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        row.connection.execute(sql, (row.entry, &self.language, &self.text, &self.link, &self.identifier, &self.order))?;
        Position::save(&Some(self.position.clone()), row, "text_line")?;
        Party::save(row, "agent", &self.agent)?;
        row.save_term("type", &self.line_type)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<TextLine> {
        let (line_type, agent) = (row.load_term("type")?, Party::load(row, "agent")?);
        // A line is never kept without a position.
        let position = Position::load(row, "text_line")?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        row.connection.query_row("SELECT content, language, link, identifier, reading_order FROM text_line WHERE entry_id = ?1", [row.entry], |columns| {
            Ok(TextLine { text: columns.get(0)?, language: columns.get(1)?, position, line_type, agent, link: columns.get(2)?, identifier: columns.get(3)?, order: columns.get(4)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = vec![LanguageText { language: self.language.clone(), text: self.text.clone() }];
        lines.extend(Term::search_line(&self.line_type));
        lines.extend(self.agent.iter().flat_map(Party::search_lines));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Element::new("ebucore:textLine").attribute("textLineId", self.identifier.as_ref()).attribute("order", self.order.as_ref()).attribute("xml:lang", self.language.as_ref());
        let mut agent = self.agent.clone();
        if self.language.is_some() {
            // The language of the line goes down to the names in it. An empty one says that nobody declared theirs.
            agent.iter_mut().flat_map(|agent| &mut agent.names).for_each(|name| name.language = Some(name.language.take().unwrap_or_default()));
        }
        // The schema asks for each of these four. One that nobody declared is there and empty.
        let element = Term::to_xml(&self.line_type, "type", element)
            .child(Element::new("ebucore:textLink").text(self.link.as_deref().unwrap_or_default()))
            .child(Element::new("ebucore:text").text(&self.text))
            .child(Party::related_agent(&agent))
            .child(self.position.start("ebucore:timestamp"));
        self.position.hold(element)
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        timeline::find(core, &["textLine"])
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<TextLine, String> {
        tell_others(node, "textLine", &["type*", "textLink", "text", "relatedAgent", "timestamp", "textLineId", "order"], not_read);
        let text = children_named(node, "text").find_map(text_of).ok_or("a line with no text")?;
        let position = Position::read(node, children_named(node, "timestamp").next(), None, not_read)?.ok_or("a line with no time")?;
        Ok(TextLine {
            text,
            language: language_of(node),
            position,
            line_type: Term::from_xml(node, "type"),
            agent: Party::read_beside(node, "relatedAgent", not_read),
            link: children_named(node, "textLink").find_map(text_of),
            identifier: attribute_of(node, "textLineId"),
            order: attribute_of(node, "order"),
        })
    }
}

#[cfg(test)]
#[path = "text_lines_tests.rs"]
mod tests;
