// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Titles: the EBUCore elements `title` and `alternativeTitle` (EBU (European Broadcasting Union) Tech 3293 §3.1,
//! WardBeckSystems/WBSps.ca-Site-building-tools#171).
//!
//! The main title has one text for each language. Every other title is an alternative title with a type (`Working Title`),
//! a status and dates.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{Passing, descriptive, Field, DATES, TERM, TEXT};
use crate::shared::{check_optional, Dates, LanguageText, Term};
use crate::xml::{attribute_of, children_named, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// Which of the two elements a title is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Main,
    Alternative,
}

/// One title, in one or more languages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Title {
    pub kind: Kind,
    pub texts: Vec<LanguageText>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub title_type: Option<Term>,
    /// Only an alternative title has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Term>,
    /// When the title was in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<Dates>,
    /// The most characters that a display of this title has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geographical_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geographical_exclusion_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Entry for Title {
    const NAME: &'static str = "titles";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("texts").with(TEXT), descriptive("type").with(TERM), descriptive("status").with(TERM),
        descriptive("dates").with(DATES), descriptive("length"), descriptive("geographical_scope"),
        descriptive("geographical_exclusion_scope"), descriptive("note").passing(Passing::OwnStays),
    ];
    const ELEMENTS: &'static [&'static str] = &["title", "alternativeTitle"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/titles/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&["main", "alternative"]);

    fn check(&self) -> Result<(), String> {
        LanguageText::check_list("a title", &self.texts)?;
        Term::check("the type", &self.title_type)?;
        Term::check("the status", &self.status)?;
        Dates::check("the dates", &self.dates)?;
        if self.kind == Kind::Main && self.status.is_some() {
            return Err("only an alternative title has a status".into());
        }
        if self.length == Some(0) {
            return Err("length is 1 or more".into());
        }
        [("the scope", &self.geographical_scope), ("the exclusion scope", &self.geographical_exclusion_scope), ("the note", &self.note)].iter().try_for_each(|(what, text)| check_optional(what, text))
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let kind = if self.kind == Kind::Main { "main" } else { "alternative" };
        row.connection.execute("INSERT INTO title VALUES (?1, ?2, ?3, ?4, ?5, ?6)", (row.entry, kind, self.length, &self.geographical_scope, &self.geographical_exclusion_scope, &self.note))?;
        row.save_texts("title", &self.texts)?;
        row.save_term("type", &self.title_type)?;
        row.save_term("status", &self.status)?;
        row.save_dates("dates", &self.dates)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Title> {
        let (texts, title_type, status, dates) = (row.load_texts("title")?, row.load_term("type")?, row.load_term("status")?, row.load_dates("dates")?);
        row.connection.query_row("SELECT kind = 'main', length, geographical_scope, geographical_exclusion_scope, note FROM title WHERE entry_id = ?1", [row.entry], |columns| {
            let kind = if columns.get(0)? { Kind::Main } else { Kind::Alternative };
            Ok(Title { kind, texts, title_type, status, dates, length: columns.get(1)?, geographical_scope: columns.get(2)?, geographical_exclusion_scope: columns.get(3)?, note: columns.get(4)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = self.texts.clone();
        lines.extend(Term::search_line(&self.title_type));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines
    }

    fn to_xml(&self) -> Element {
        let mut element = Element::new(if self.kind == Kind::Main { "ebucore:title" } else { "ebucore:alternativeTitle" });
        element = Term::to_xml(&self.title_type, "type", element);
        element = Term::to_xml(&self.status, "status", element);
        element = Dates::to_xml(&self.dates, element)
            .attribute("length", self.length)
            .attribute("geographicalScope", self.geographical_scope.as_ref())
            .attribute("geographicalExclusionScope", self.geographical_exclusion_scope.as_ref())
            .attribute("note", self.note.as_ref());
        self.texts.iter().fold(element, |element, text| element.child(text.to_xml("dc:title")))
    }

    fn from_xml(node: Node, _not_read: &mut Vec<String>) -> Result<Title, String> {
        let length = attribute_of(node, "length").map(|text| text.parse().map_err(|_| format!("length {text:?} is not a number"))).transpose()?;
        Ok(Title {
            kind: if node.tag_name().name() == "title" { Kind::Main } else { Kind::Alternative },
            texts: children_named(node, "title").filter_map(LanguageText::from_xml).collect(),
            title_type: Term::from_xml(node, "type"),
            status: Term::from_xml(node, "status"),
            dates: Dates::from_xml(node),
            length,
            geographical_scope: attribute_of(node, "geographicalScope"),
            geographical_exclusion_scope: attribute_of(node, "geographicalExclusionScope"),
            note: attribute_of(node, "note"),
        })
    }
}

#[cfg(test)]
#[path = "titles_tests.rs"]
mod tests;
