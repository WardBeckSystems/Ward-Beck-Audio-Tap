// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Descriptions: the EBUCore element `description` (EBU (European Broadcasting Union) Tech 3293 §3.1,
//! WardBeckSystems/WBSps.ca-Site-building-tools#175).
//!
//! ```json
//! {"texts": [{"language": "en", "text": "…"}, {"language": "fr-CA", "text": "…"}],
//!   "type": {"label": "Synopsis", "link": "https://www.ebu.ch/metadata/cs/ebu_DescriptionTypeCodeCS.xml#2"}}
//! {"texts": [{"language": "en", "text": "…"}], "type": {"label": "take note"}}
//! ```
//!
//! One description is one text in one or more languages, and an asset has as many as it needs. The type says which it is:
//! a synopsis, a take note, a room note. The EBU has a term for a synopsis and none for the other two, so they have a label
//! and no link.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{Passing, descriptive, Field, DATES, PARTY, TERM, TEXT};
use crate::shared::{check_optional, Dates, LanguageText, Term};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, tell_others, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// One description, in one or more languages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    pub texts: Vec<LanguageText>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub description_type: Option<Term>,
    /// Who wrote it. A person is named in a document only when the person agreed to that (people.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributor: Option<Party>,
    /// When the description was written, or was in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<Dates>,
    /// The most characters that a display of this description has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geographical_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geographical_exclusion_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Entry for Description {
    const NAME: &'static str = "descriptions";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("texts").with(TEXT), descriptive("type").with(TERM), descriptive("attributor").with(PARTY),
        descriptive("dates").with(DATES), descriptive("length"), descriptive("geographical_scope"),
        descriptive("geographical_exclusion_scope"), descriptive("note").passing(Passing::OwnStays),
    ];
    const ELEMENTS: &'static [&'static str] = &["description"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/descriptions/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&[]);

    fn check(&self) -> Result<(), String> {
        LanguageText::check_list("a description", &self.texts)?;
        // A check of the link against its vocabulary goes here when the crate of the vocabularies (#194) can be used.
        Term::check("the type", &self.description_type)?;
        Party::check_optional("the attributor", &self.attributor)?;
        Dates::check("the dates", &self.dates)?;
        if self.length == Some(0) {
            return Err("length is 1 or more".into());
        }
        [("the scope", &self.geographical_scope), ("the exclusion scope", &self.geographical_exclusion_scope), ("the note", &self.note)].iter().try_for_each(|(what, text)| check_optional(what, text))
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO description VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, self.length, &self.geographical_scope, &self.geographical_exclusion_scope, &self.note))?;
        row.save_texts("description", &self.texts)?;
        row.save_term("type", &self.description_type)?;
        row.save_dates("dates", &self.dates)?;
        Party::save(row, "attributor", &self.attributor)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Description> {
        let (texts, description_type, dates, attributor) = (row.load_texts("description")?, row.load_term("type")?, row.load_dates("dates")?, Party::load(row, "attributor")?);
        row.connection.query_row("SELECT length, geographical_scope, geographical_exclusion_scope, note FROM description WHERE entry_id = ?1", [row.entry], |columns| {
            Ok(Description { texts, description_type, attributor, dates, length: columns.get(0)?, geographical_scope: columns.get(1)?, geographical_exclusion_scope: columns.get(2)?, note: columns.get(3)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = self.texts.clone();
        lines.extend(Term::search_line(&self.description_type));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Term::to_xml(&self.description_type, "type", Element::new("ebucore:description"));
        let element = Dates::to_xml(&self.dates, element)
            .attribute("length", self.length)
            .attribute("geographicalScope", self.geographical_scope.as_ref())
            .attribute("geographicalExclusionScope", self.geographical_exclusion_scope.as_ref())
            .attribute("note", self.note.as_ref());
        Party::add_attributor(&self.attributor, self.texts.iter().fold(element, |element, text| element.child(text.to_xml("dc:description"))))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Description, String> {
        let length = attribute_of(node, "length").map(|text| text.parse().map_err(|_| format!("length {text:?} is not a number"))).transpose()?;
        tell_others(node, "description", &["type*", "year", "date", "time", "start*", "end*", "period", "length", "geographical*", "note", "description", "attributor"], not_read);
        Ok(Description {
            texts: children_named(node, "description").filter_map(LanguageText::from_xml).collect(),
            description_type: Term::from_xml(node, "type"),
            attributor: Party::read_beside(node, "attributor", not_read),
            dates: Dates::from_xml(node),
            length,
            geographical_scope: attribute_of(node, "geographicalScope"),
            geographical_exclusion_scope: attribute_of(node, "geographicalExclusionScope"),
            note: attribute_of(node, "note"),
        })
    }
}

#[cfg(test)]
#[path = "descriptions_tests.rs"]
mod tests;
