// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Sources: the EBUCore element `dc:source` (EBU (European Broadcasting Union) Tech 3293,
//! WardBeckSystems/WBSps.ca-Site-building-tools#181).
//!
//! It says in words, or by an identifier, what an asset was made from: the flow, the microphone, the take. In EBUCore it is
//! text with a language and nothing more. A link between two assets that a program can follow is a relation (#183).

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field};
use crate::shared::{check_language, check_text, LanguageText};
use crate::xml::Element;
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// One statement of what the asset was made from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStatement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub text: String,
}

impl Entry for SourceStatement {
    const NAME: &'static str = "sources";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[descriptive("language"), descriptive("text")];
    const ELEMENTS: &'static [&'static str] = &["source"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/sources/1.sql")];

    fn check(&self) -> Result<(), String> {
        check_text("a source", &self.text)?;
        check_language(&self.language)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO source_statement VALUES (?1, ?2, ?3)", (row.entry, &self.language, &self.text)).map(|_| ())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<SourceStatement> {
        row.connection.query_row("SELECT language, content FROM source_statement WHERE entry_id = ?1", [row.entry], |columns| Ok(SourceStatement { language: columns.get(0)?, text: columns.get(1)? }))
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        vec![LanguageText { language: self.language.clone(), text: self.text.clone() }]
    }

    fn to_xml(&self) -> Element {
        Element::new("dc:source").attribute("xml:lang", self.language.as_ref()).text(&self.text)
    }

    fn from_xml(node: Node, _not_read: &mut Vec<String>) -> Result<SourceStatement, String> {
        let LanguageText { language, text } = LanguageText::from_xml(node).ok_or("a source is empty")?;
        Ok(SourceStatement { language, text })
    }

    /// Dublin Core asks for the identifier of the source in a formal system: here its UUID (Universally Unique Identifier).
    fn from_source(source: &str) -> Vec<SourceStatement> {
        vec![SourceStatement { language: None, text: format!("urn:uuid:{source}") }]
    }
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
