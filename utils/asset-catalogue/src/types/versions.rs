// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Versions: the EBUCore element `version` (EBU (European Broadcasting Union) Tech 3293 §3.5,
//! WardBeckSystems/WBSps.ca-Site-building-tools#186).
//!
//! A version is a label, such as `Mix 3` or `clean`, with a type. What the asset is a version of is the relation
//! `isVersionOf` (#183): the graph has that edge, and it is not kept a second time here.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, TERM};
use crate::shared::{check_language, check_text, LanguageText, Term};
use crate::xml::{tell_others, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The label of one version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What kind of version it is: a mix revision, a language version.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub version_type: Option<Term>,
}

impl Entry for Version {
    const NAME: &'static str = "versions";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[descriptive("label"), descriptive("language"), descriptive("type").with(TERM)];
    const ELEMENTS: &'static [&'static str] = &["version"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/versions/1.sql")];

    fn check(&self) -> Result<(), String> {
        check_text("the label of a version", &self.label)?;
        check_language(&self.language)?;
        Term::check("the type", &self.version_type)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO version VALUES (?1, ?2, ?3)", (row.entry, &self.language, &self.label))?;
        row.save_term("type", &self.version_type)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Version> {
        let version_type = row.load_term("type")?;
        row.connection.query_row("SELECT label, language FROM version WHERE entry_id = ?1", [row.entry], |columns| Ok(Version { label: columns.get(0)?, language: columns.get(1)?, version_type }))
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = vec![LanguageText { language: self.language.clone(), text: self.label.clone() }];
        lines.extend(Term::search_line(&self.version_type));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Element::new("ebucore:version").attribute("xml:lang", self.language.as_ref());
        Term::to_xml(&self.version_type, "type", element).text(&self.label)
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Version, String> {
        tell_others(node, "version", &["type*"], not_read);
        let LanguageText { language, text } = LanguageText::from_xml(node).ok_or("a version has no label")?;
        Ok(Version { label: text, language, version_type: Term::from_xml(node, "type") })
    }
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
