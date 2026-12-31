// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Type, genre and audience: the EBUCore element `type` (EBU (European Broadcasting Union) Tech 3293 §3.11 and §3.16,
//! WardBeckSystems/WBSps.ca-Site-building-tools#177).
//!
//! ```json
//! {"kind": "genre", "term": {"label": "Music", "link": "https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#3.1.1.10.4"}}
//! ```
//!
//! A value is picked from a classification scheme and not typed: it has the link of the term and its label. `check_picked`
//! is the one place that says so, and it asks the lists of vocabularies.rs when the Tap has them.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{Passing, descriptive, Field, TERM};
use crate::shared::{check_optional, LanguageText, Term};
use crate::xml::{attribute_of, is_ebucore, tell_others, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The kinds: the elements inside `type`, in the order of the schema.
const KINDS: [&str; 5] = ["genre", "objectType", TARGET_AUDIENCE, AUDIENCE_LEVEL, "contentFormat"];
const TARGET_AUDIENCE: &str = "targetAudience";
const AUDIENCE_LEVEL: &str = "audienceLevel";

/// One genre, type of object, audience or content format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentType {
    /// One of `KINDS`.
    pub kind: String,
    pub term: Term,
    /// The rank among several genres or content formats: `1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// The system that defines an audience: EBUCore formatLabel and formatLink.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<Term>,
    /// Why this audience was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Checks that a term was picked from a scheme and not typed: it has a link, and the label that belongs to it.
///
/// When the scheme of the link is among the lists that the Tap has (vocabularies.rs, #194), the term has to be in it
/// under this label. A scheme that is not there is not checked: the term is still a link and a label.
fn check_picked(kind: &str, term: &Term) -> Result<(), String> {
    if term.link.is_none() || term.label.is_none() {
        return Err(format!("a {kind} is picked from a classification scheme: it needs the link and the label of its term"));
    }
    Term::check(&format!("the {kind}"), &Some(term.clone()))?;
    crate::vocabularies::refuse_unlisted(&format!("the {kind}"), term)
}

/// Gives the elements inside an element `type` that this catalogue keeps.
fn kinds_in<'node, 'input>(parent: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
    parent.children().filter(|child| child.is_element() && KINDS.contains(&child.tag_name().name())).collect()
}

impl Entry for ContentType {
    const NAME: &'static str = "types";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("term").with(TERM), descriptive("level"), descriptive("system").with(TERM),
        descriptive("reason"), descriptive("note").passing(Passing::OwnStays),
    ];
    const ELEMENTS: &'static [&'static str] = &["type"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/types/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&KINDS);

    fn check(&self) -> Result<(), String> {
        let kind = self.kind.as_str();
        if !KINDS.contains(&kind) {
            return Err(format!("kind is one of {}", KINDS.join(", ")));
        }
        check_picked(kind, &self.term)?;
        let audience = [TARGET_AUDIENCE, AUDIENCE_LEVEL].contains(&kind);
        if !audience && (self.system.is_some() || self.reason.is_some()) {
            return Err(format!("only an audience has a system and a reason, not a {kind}"));
        }
        if self.level.is_some() && (audience || kind == "objectType") {
            return Err(format!("only a genre and a content format have a level, not a {kind}"));
        }
        Term::check("the system", &self.system)?;
        [("the level", &self.level), ("the reason", &self.reason), ("the note", &self.note)].iter().try_for_each(|(what, text)| check_optional(what, text))
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO content_type VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, &self.kind, &self.level, &self.reason, &self.note))?;
        row.save_term("term", &Some(self.term.clone()))?;
        row.save_term("system", &self.system)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<ContentType> {
        let (term, system) = (row.load_term("term")?.unwrap_or_default(), row.load_term("system")?);
        row.connection.query_row("SELECT kind, level, reason, note FROM content_type WHERE entry_id = ?1", [row.entry], |columns| {
            Ok(ContentType { kind: columns.get(0)?, term, level: columns.get(1)?, system, reason: columns.get(2)?, note: columns.get(3)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let notes = [&self.reason, &self.note].into_iter().flatten().map(|text| LanguageText::plain(text));
        Term::search_line(&Some(self.term.clone())).into_iter().chain(notes).collect()
    }

    fn to_xml(&self) -> Element {
        let element = Term::to_xml(&Some(self.term.clone()), "type", Element::new(&format!("ebucore:{}", self.kind)));
        let element = Term::to_xml(&self.system, "format", element).attribute("level", self.level.as_ref()).attribute("reason", self.reason.as_ref());
        Element::new("ebucore:type").attribute("note", self.note.as_ref()).child(element)
    }

    /// Gives each value in each element `type`, or the element itself when it has none that can be read.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        let parents: Vec<Node<'node, 'input>> = core.children().filter(|child| is_ebucore(*child, "type")).collect();
        parents.into_iter().flat_map(|parent| Some(kinds_in(parent)).filter(|kinds| !kinds.is_empty()).unwrap_or(vec![parent])).collect()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<ContentType, String> {
        let kind = node.tag_name().name();
        let parent = node.parent().filter(|_| kind != "type").ok_or("a type with no genre, objectType, audience or contentFormat")?;
        let siblings = kinds_in(parent);
        // The note is of the whole element: it is kept when that has one value.
        let alone = siblings.len() == 1;
        if siblings.first() == Some(&node) {
            let kept: Vec<&str> = KINDS.into_iter().chain(Some("note").filter(|_| alone)).collect();
            tell_others(parent, "type", &kept, not_read);
        }
        tell_others(node, kind, &["type*", "format*", "level", "reason"], not_read);
        Ok(ContentType {
            kind: kind.into(),
            term: Term::from_xml(node, "type").unwrap_or_default(),
            level: attribute_of(node, "level"),
            system: Term::from_xml(node, "format"),
            reason: attribute_of(node, "reason"),
            note: attribute_of(parent, "note").filter(|_| alone),
        })
    }
}

#[cfg(test)]
#[path = "content_types_tests.rs"]
mod tests;
