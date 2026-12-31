// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Subjects, topics, themes and tags: the EBUCore elements `subject`, `topic` and `theme` (EBU (European Broadcasting Union)
//! Tech 3293 §3.2 and §3.8, WardBeckSystems/WBSps.ca-Site-building-tools#174).
//!
//! ```json
//! {"kind": "subject", "texts": [{"language": "en", "text": "winter"}], "link": "https://…", "type": {"label": "tag"},
//!   "attributor": {"who": "person", "names": [{"text": "…"}], "agreed": true}}
//! {"kind": "theme", "type": {"label": "Solidarity", "link": "https://…"}}
//! ```
//!
//! A subject has its words in `texts` and the link of its term in `link`. A tag is a subject with the type `tag`, and its
//! `attributor` is who tagged it. A topic and a theme are only a term: EBUCore has no other place for them.
//!
//! The attributor can be a person. The tag always goes into the document; the name of a person goes with it only when the
//! person agreed to that (people.rs).

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{Passing, descriptive, Field, PARTY, TERM, TEXT};
use crate::shared::{check_link, check_optional, LanguageText, Term};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// Which of the three elements it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Subject,
    Topic,
    Theme,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Subject => "subject",
            Kind::Topic => "topic",
            Kind::Theme => "theme",
        }
    }
}

/// One subject, topic, theme or tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    pub kind: Kind,
    /// The words of a subject, one text for each language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<LanguageText>,
    /// The term of a vocabulary that the subject is: EBUCore subjectCode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definitions: Vec<LanguageText>,
    /// Of a subject: `tag`, or the vocabulary of its words. Of a topic or a theme: the term itself.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub subject_type: Option<Term>,
    /// Who chose the subject or wrote the tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributor: Option<Party>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Entry for Subject {
    const NAME: &'static str = "subjects";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("texts").with(TEXT), descriptive("link"), descriptive("definitions").with(TEXT),
        descriptive("type").with(TERM), descriptive("attributor").with(PARTY), descriptive("note").passing(Passing::OwnStays),
    ];
    const ELEMENTS: &'static [&'static str] = &["subject", "topic", "theme"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/subjects/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&["subject", "topic", "theme"]);

    // A check of the link against its vocabulary goes here when the crate of the vocabularies (#194) can be used.
    fn check(&self) -> Result<(), String> {
        let name = self.kind.name();
        let has_words = !self.texts.is_empty() || self.link.is_some();
        match self.kind {
            Kind::Subject if !has_words => return Err("a subject needs a text or a link".into()),
            Kind::Topic | Kind::Theme if has_words || !self.definitions.is_empty() => return Err(format!("a {name} has its words and its link in its type")),
            Kind::Topic | Kind::Theme if self.subject_type.is_none() => return Err(format!("a {name} needs its type: the label and the link of the term")),
            _ => {}
        }
        for (what, texts) in [("the subject", &self.texts), ("the definition", &self.definitions)] {
            if !texts.is_empty() {
                LanguageText::check_list(what, texts)?;
            }
        }
        check_link(&format!("the link of the {name}"), &self.link)?;
        Term::check(&format!("the type of the {name}"), &self.subject_type)?;
        Party::check_optional("the attributor", &self.attributor)?;
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO subject VALUES (?1, ?2, ?3, ?4)", (row.entry, self.kind.name(), &self.link, &self.note))?;
        row.save_texts("subject", &self.texts)?;
        row.save_texts("definition", &self.definitions)?;
        row.save_term("type", &self.subject_type)?;
        Party::save(row, "attributor", &self.attributor)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Subject> {
        let (kind, link, note): (String, _, _) = row.connection.query_row("SELECT kind, link, note FROM subject WHERE entry_id = ?1", [row.entry], |columns| Ok((columns.get(0)?, columns.get(1)?, columns.get(2)?)))?;
        Ok(Subject {
            kind: [Kind::Topic, Kind::Theme].into_iter().find(|known| known.name() == kind).unwrap_or(Kind::Subject),
            texts: row.load_texts("subject")?,
            link,
            definitions: row.load_texts("definition")?,
            subject_type: row.load_term("type")?,
            attributor: Party::load(row, "attributor")?,
            note,
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = self.texts.clone();
        lines.extend(self.definitions.iter().cloned());
        lines.extend(Term::search_line(&self.subject_type));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines
    }

    fn to_xml(&self) -> Element {
        let mut element = Term::to_xml(&self.subject_type, "type", Element::new(&format!("ebucore:{}", self.kind.name()))).attribute("note", self.note.as_ref());
        for text in &self.texts {
            element.push(text.to_xml("dc:subject"));
        }
        if let Some(link) = &self.link {
            element.push(Element::new("ebucore:subjectCode").text(link));
        }
        for definition in &self.definitions {
            element.push(definition.to_xml("ebucore:subjectDefinition"));
        }
        Party::add_attributor(&self.attributor, element)
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Subject, String> {
        let kind = match node.tag_name().name() {
            "topic" => Kind::Topic,
            "theme" => Kind::Theme,
            _ => Kind::Subject,
        };
        tell_others(node, kind.name(), &["type*", "note", "subject", "subjectCode", "subjectDefinition", "attributor"], not_read);
        Ok(Subject {
            kind,
            texts: children_named(node, "subject").filter_map(LanguageText::from_xml).collect(),
            link: children_named(node, "subjectCode").next().and_then(text_of),
            definitions: children_named(node, "subjectDefinition").filter_map(LanguageText::from_xml).collect(),
            subject_type: Term::from_xml(node, "type"),
            attributor: Party::read_beside(node, "attributor", not_read),
            note: attribute_of(node, "note"),
        })
    }
}

#[cfg(test)]
#[path = "subjects_tests.rs"]
mod tests;
