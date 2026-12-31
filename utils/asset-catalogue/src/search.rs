// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Full-text search over every text of every data type. The index is written in the transaction of the edit, so an edit is
//! found as soon as it is answered.

use crate::error::{refused, Result};
use crate::store::{data_type_of, Store};
use serde::Serialize;

/// The most values in one answer.
const MOST_FOUND: u32 = 200;

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// The start of each word that must be in one text. Capitals and accents do not count.
    pub words: String,
    /// Only texts in this language: `fr` finds `fr-CA` too.
    pub language: Option<String>,
    /// Only this data type.
    pub data_type: Option<String>,
    /// The most values to give; 0 is 50.
    pub limit: u32,
}

/// One text that was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    pub uuid: String,
    pub entry_id: i64,
    pub data_type: String,
    pub language: Option<String>,
    pub text: String,
}

/// Gives the words as a query of the index. Why the quotes: each word is then only text, and never an operator.
pub(crate) fn query_of(words: &str) -> Option<String> {
    // A word with no letter or digit has nothing to look for, and the index refuses it.
    let quoted: Vec<String> = words.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).map(|word| format!("\"{}\"*", word.replace('"', "\"\""))).collect();
    (!quoted.is_empty()).then(|| quoted.join(" "))
}

impl Store {
    /// Gives the texts that have all the words, the best first.
    pub fn search(&self, search: &Search) -> Result<Vec<Found>> {
        let Some(query) = query_of(&search.words) else { return refused("search: a word to look for") };
        let data_type = search.data_type.as_deref().map(data_type_of).transpose()?.map(|data_type| data_type.name);
        let limit = if search.limit == 0 { 50 } else { search.limit.min(MOST_FOUND) };
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT asset_uuid, entry_id, data_type, language, search_line.content
             FROM search_index JOIN search_line ON line_id = search_index.rowid JOIN entry USING (entry_id)
             WHERE search_index MATCH ?1
               AND (?2 IS NULL OR lower(language) = lower(?2) OR substr(lower(language), 1, length(?2) + 1) = lower(?2) || '-')
               AND (?3 IS NULL OR data_type = ?3)
             ORDER BY search_index.rank, line_id LIMIT ?4",
        )?;
        let rows = statement.query_map((query, &search.language, data_type, limit), |row| Ok(Found { uuid: row.get(0)?, entry_id: row.get(1)?, data_type: row.get(2)?, language: row.get(3)?, text: row.get(4)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Gives the assets that have exactly this identifier (#172), in the order of their UUIDs (Universally Unique
    /// Identifiers). `scheme`: only an identifier whose scheme has this label; capitals do not count there. The value is
    /// compared as it is written: the zeros in front and the capitals count. Why: a line of a day log names its recording by
    /// its house number, and the start of a word is not enough to play it (WardBeckSystems/WBSps.ca-Site-building-tools#166).
    pub fn assets_with_identifier(&self, value: &str, scheme: Option<&str>) -> Result<Vec<String>> {
        if value.is_empty() {
            return refused("identifier: the value to look for");
        }
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT DISTINCT asset_uuid FROM identifier JOIN entry USING (entry_id)
             WHERE value = ?1 AND data_type = 'identifiers'
               AND (?2 IS NULL OR EXISTS (SELECT 1 FROM entry_term WHERE entry_term.entry_id = entry.entry_id AND field = 'scheme' AND lower(label) = lower(?2)))
             ORDER BY asset_uuid",
        )?;
        let rows = statement.query_map((value, scheme), |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
