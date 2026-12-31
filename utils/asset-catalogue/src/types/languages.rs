// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Languages: the EBUCore element `language` (EBU (European Broadcasting Union) Tech 3293,
//! WardBeckSystems/WBSps.ca-Site-building-tools#182).
//!
//! ```json
//! {"language": "fr-CA", "on": {"kind": "track", "name": "2"},
//!   "purpose": {"label": "Main Original Language", "link": "https://www.ebu.ch/metadata/cs/ebu_LanguagePurposeCodeCS.xml#1.1"}}
//! ```
//!
//! - A language belongs to a track or a bus. `recording` is for a document that names none.
//! - Only a person sets it, here or by importing a document. No part of the Tap that listens to the sound may add one
//!   (`BY_PERSON_ONLY`): a guess would look like a fact.
//! - EBUCore has no place for the track in `language`, but for the note. So the first line of the note is `track: 2` or
//!   `bus: Programme`, and the note itself follows.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, TERM};
use crate::shared::{check_language, check_optional, check_text, LanguageText, Term};
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// What the language is on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaceKind {
    Track,
    Bus,
    /// The recording as a whole.
    Recording,
}

impl PlaceKind {
    fn name(self) -> &'static str {
        match self {
            PlaceKind::Track => "track",
            PlaceKind::Bus => "bus",
            PlaceKind::Recording => "recording",
        }
    }
}

/// The track or the bus that has the language.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub kind: PlaceKind,
    /// Its name or its number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One language of one track or bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Language {
    /// A code of ISO (International Organization for Standardization) 639, with a region when it is known: `en`, `fr-CA`.
    pub language: String,
    pub on: Place,
    /// What the language is there for: the dialogue, a described audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<Term>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Splits the note of a document into the track or the bus and the note itself.
fn place_and_note(note: Option<String>) -> (Place, Option<String>) {
    let (first, rest) = note.as_deref().map(|note| note.split_once('\n').unwrap_or((note, ""))).unwrap_or_default();
    let named = [PlaceKind::Track, PlaceKind::Bus].into_iter().find_map(|kind| {
        let name = first.strip_prefix(kind.name())?.strip_prefix(": ")?.trim();
        Some(Place { kind, name: Some(name.to_string()).filter(|name| !name.is_empty()) })
    });
    match named {
        Some(place) => (place, Some(rest.trim().to_string()).filter(|rest| !rest.is_empty())),
        None => (Place { kind: PlaceKind::Recording, name: None }, note),
    }
}

impl Entry for Language {
    const NAME: &'static str = "languages";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("language"), descriptive("on").with(&[descriptive("kind"), descriptive("name")]),
        descriptive("purpose").with(TERM), descriptive("note"),
    ];
    const ELEMENTS: &'static [&'static str] = &["language"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/languages/1.sql")];
    const BY_PERSON_ONLY: bool = true;

    // A check of the code and of the purpose against their vocabularies goes here when the crate of #194 can be used.
    fn check(&self) -> Result<(), String> {
        check_language(&Some(self.language.clone()))?;
        let code = self.language.split('-').next().unwrap_or_default();
        if code.len() > 3 || code.eq_ignore_ascii_case("und") {
            return Err(format!("language {:?} does not start with a code of ISO 639, such as en or fra; a language that nobody knows is left out", self.language));
        }
        let kind = self.on.kind.name();
        match &self.on.name {
            Some(_) if self.on.kind == PlaceKind::Recording => return Err("a recording has no name here".into()),
            None if self.on.kind != PlaceKind::Recording => return Err(format!("the {kind} needs its name or its number")),
            Some(name) if name.contains('\n') || name != name.trim() => return Err(format!("the name of the {kind} has spaces around it or a line break")),
            Some(name) => check_text(&format!("the name of the {kind}"), name)?,
            None => {}
        }
        Term::check("the purpose", &self.purpose)?;
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO language VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, &self.language, self.on.kind.name(), &self.on.name, &self.note))?;
        row.save_term("purpose", &self.purpose)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Language> {
        let purpose = row.load_term("purpose")?;
        row.connection.query_row("SELECT language, place, name, note FROM language WHERE entry_id = ?1", [row.entry], |columns| {
            let place: String = columns.get(1)?;
            let kind = [PlaceKind::Track, PlaceKind::Bus].into_iter().find(|known| known.name() == place).unwrap_or(PlaceKind::Recording);
            Ok(Language { language: columns.get(0)?, on: Place { kind, name: columns.get(2)? }, purpose, note: columns.get(3)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let texts = [Some(&self.language), self.on.name.as_ref(), self.note.as_ref()];
        texts.into_iter().flatten().map(|text| LanguageText::plain(text)).chain(Term::search_line(&self.purpose)).collect()
    }

    fn to_xml(&self) -> Element {
        let place = self.on.name.as_ref().map(|name| format!("{}: {name}", self.on.kind.name()));
        let note = place.into_iter().chain(self.note.clone()).collect::<Vec<_>>().join("\n");
        Term::to_xml(&self.purpose, "type", Element::new("ebucore:language"))
            .attribute("note", Some(note).filter(|note| !note.is_empty()))
            .child(Element::new("dc:language").text(&self.language))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Language, String> {
        tell_others(node, "language", &["type*", "note", "language"], not_read);
        let language = children_named(node, "language").next().and_then(text_of).ok_or("a language with no code")?;
        let (on, note) = place_and_note(attribute_of(node, "note"));
        Ok(Language { language, on, purpose: Term::from_xml(node, "type"), note })
    }
}

#[cfg(test)]
#[path = "languages_tests.rs"]
mod tests;
