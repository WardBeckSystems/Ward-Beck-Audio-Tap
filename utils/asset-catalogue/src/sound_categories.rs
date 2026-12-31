// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The picker of sound categories (WardBeckSystems/WBSps.ca-Site-building-tools#151): the list of the UCS (Universal Category System),
//! read from the file that the user downloads.
//!
//! **The list is not in this repository.** Its home page calls UCS "a public domain initiative", and neither that page nor any
//! file of version 8.2.1 has a licence or says who may publish the list again. So the user gets it from
//! <https://universalcategorysystem.com/> and imports the file `Soundminer/_categorylist.csv` of that download, a CSV (Comma
//! Separated Values) table.
//!
//! A category that is picked is a subject (types/subjects.rs) of the asset: its text is the name of the category, and its
//! link is the home page of UCS with the code (the CatID) after `#`. So it goes into the documents like every other term.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

/// What stands before the code in the link of a category.
const LINK: &str = "https://universalcategorysystem.com/#";
const SYSTEM: &str = "Universal Category System";
/// The most rows of a list, and the longest code. UCS 8.2.1 has 753 rows and codes of 7 to 8 letters.
const MOST_ROWS: usize = 20_000;
const LONGEST_CODE: usize = 32;

/// Tells whether `link` is the link of a category of this picker.
pub(crate) fn is_ours(link: &str) -> bool {
    link.starts_with(LINK)
}

/// The names of a category in one language.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Names {
    pub category: String,
    pub subcategory: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub synonyms: Vec<String>,
}

/// One category.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    /// The CatID of UCS: `AIRBlow`.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// By language; `en` is always there.
    pub names: BTreeMap<String, Names>,
}

/// The list that the picker shows. This is also the form in which it is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryList {
    pub system: String,
    /// As the user declared it: the file does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub source: String,
    pub categories: Vec<Category>,
}

/// Splits a CSV text into rows of fields. A field in quotes can have commas, line ends and doubled quotes.
fn rows_of(text: &str) -> Result<Vec<Vec<String>>, String> {
    let (mut rows, mut row, mut field, mut is_quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut characters = text.trim_start_matches('\u{FEFF}').chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' if is_quoted && characters.peek() == Some(&'"') => {
                characters.next();
                field.push('"');
            }
            '"' if is_quoted || field.is_empty() => is_quoted = !is_quoted,
            ',' if !is_quoted => row.push(std::mem::take(&mut field)),
            '\r' if !is_quoted => {}
            '\n' if !is_quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if is_quoted {
        return Err("the file ends inside a quoted field: it is not complete".into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|field| !field.trim().is_empty()));
    Ok(rows)
}

/// The columns of the names in one language.
struct Columns {
    language: String,
    category: usize,
    subcategory: usize,
    synonyms: Option<usize>,
}

/// Finds the columns of each language: `Category_fr`, `SubCategory_fr`, `Synonyms_fr`. English has no ending.
fn columns_of(header: &[String]) -> Result<Vec<Columns>, String> {
    let find = |name: &str| header.iter().position(|title| title.trim().eq_ignore_ascii_case(name));
    let missing = |name: &str| format!("no column {name:?}: this is not the category list of UCS");
    let english = Columns {
        language: "en".into(),
        category: find("Category").ok_or_else(|| missing("Category"))?,
        subcategory: find("SubCategory").ok_or_else(|| missing("SubCategory"))?,
        synonyms: header.iter().position(|title| title.trim().to_ascii_lowercase().starts_with("synonyms -")),
    };
    let others = header.iter().enumerate().filter_map(|(category, title)| {
        let language = title.trim().strip_prefix("Category_")?;
        Some(Columns { language: language.into(), category, subcategory: find(&format!("SubCategory_{language}"))?, synonyms: find(&format!("Synonyms_{language}")) })
    });
    Ok([english].into_iter().chain(others).collect())
}

impl CategoryList {
    /// Reads the file `_categorylist.csv` of UCS. `version`: as the user declares it. A row that is wrong refuses the file:
    /// a list with a hole would be taken for the whole one.
    pub fn read(text: &str, version: Option<&str>) -> Result<CategoryList, String> {
        if text.starts_with("PK") {
            return Err("this is a workbook: import the file Soundminer/_categorylist.csv of the same download".into());
        }
        let rows = rows_of(text)?;
        let (header, rows) = rows.split_first().ok_or("the file is empty")?;
        let columns = columns_of(header)?;
        let find = |name: &str| header.iter().position(|title| title.trim().eq_ignore_ascii_case(name));
        let (code_column, explanation_column) = (find("CatID").ok_or("no column \"CatID\": this is not the category list of UCS")?, find("Explanations"));
        if rows.is_empty() || rows.len() > MOST_ROWS {
            return Err(format!("the list has {} rows; it has from 1 to {MOST_ROWS}", rows.len()));
        }
        let (mut categories, mut codes) = (Vec::new(), HashSet::new());
        for (number, row) in rows.iter().enumerate() {
            let field = |column: usize| row.get(column).map(|field| field.trim()).unwrap_or_default();
            let wrong = |reason: &str| format!("row {}: {reason}", number + 2);
            let code = field(code_column);
            if code.is_empty() || code.len() > LONGEST_CODE || !code.bytes().all(|letter| letter.is_ascii_alphanumeric()) {
                return Err(wrong("the CatID is not a word of letters and digits"));
            }
            if !codes.insert(code.to_ascii_uppercase()) {
                return Err(wrong(&format!("the CatID {code} is there twice")));
            }
            let mut names = BTreeMap::new();
            for column in &columns {
                let (category, subcategory) = (field(column.category), field(column.subcategory));
                if !category.is_empty() && !subcategory.is_empty() {
                    let synonyms = column.synonyms.map(field).unwrap_or_default().split([',', '，', '、']).map(str::trim).filter(|word| !word.is_empty()).map(str::to_string).collect();
                    names.insert(column.language.clone(), Names { category: category.into(), subcategory: subcategory.into(), synonyms });
                }
            }
            if !names.contains_key("en") {
                return Err(wrong("the category or the subcategory is empty"));
            }
            let explanation = explanation_column.map(field).filter(|text| !text.is_empty()).map(str::to_string);
            categories.push(Category { code: code.into(), explanation, names });
        }
        Ok(CategoryList { system: SYSTEM.into(), version: version.map(str::trim).filter(|version| !version.is_empty()).map(str::to_string), source: "https://universalcategorysystem.com/".into(), categories })
    }

    /// Gives the languages of the names.
    pub fn languages(&self) -> Vec<&str> {
        let mut languages: Vec<&str> = self.categories.iter().flat_map(|category| category.names.keys()).map(String::as_str).collect();
        languages.sort_unstable();
        languages.dedup();
        languages
    }

    /// Gives the top categories for the first list of the picker: `[{category, name, count}]`. `category` is the English name.
    pub fn top(&self, language: &str) -> Value {
        let mut top: Vec<(&str, &str, usize)> = Vec::new();
        for category in &self.categories {
            let english = category.names["en"].category.as_str();
            match top.iter_mut().find(|(name, _, _)| *name == english) {
                Some((_, _, count)) => *count += 1,
                None => top.push((english, &category.names_in(language).category, 1)),
            }
        }
        top.into_iter().map(|(category, name, count)| json!({"category": category, "name": name, "count": count})).collect()
    }

    /// Gives the categories inside `category`, or those that have every word in `words`, the best first, for the second
    /// list of the picker: `[{code, name, category, subcategory, explanation, value}]`. `value` is ready for `add` to the subjects of an asset.
    pub fn pick(&self, category: Option<&str>, words: Option<&str>, language: &str, limit: usize) -> Value {
        let words: Vec<String> = words.unwrap_or_default().split_whitespace().map(str::to_lowercase).collect();
        let inside = |entry: &&Category| category.is_none_or(|wanted| entry.names["en"].category.eq_ignore_ascii_case(wanted.trim()));
        let mut found: Vec<(u32, &Category)> = self.categories.iter().filter(inside).filter_map(|entry| Some((entry.grade(&words, language)?, entry))).collect();
        // The order of the list stays among equals.
        found.sort_by_key(|(grade, _)| std::cmp::Reverse(*grade));
        found.into_iter().take(limit).map(|(_, entry)| self.shown(entry, language)).collect()
    }

    fn shown(&self, entry: &Category, language: &str) -> Value {
        let (english, names) = (&entry.names["en"], entry.names_in(language));
        let full_name = format!("{}-{}", english.category, english.subcategory);
        let system = [("label", Some(&self.system)), ("source", self.version.as_ref())].into_iter().filter_map(|(field, text)| Some((field.to_string(), json!(text?)))).collect::<serde_json::Map<_, _>>();
        let value = json!({"kind": "subject", "texts": [{"language": "en", "text": full_name}], "link": format!("{LINK}{}", entry.code), "type": system});
        json!({"code": entry.code, "name": full_name, "category": names.category, "subcategory": names.subcategory, "explanation": entry.explanation, "value": value})
    }
}

impl Category {
    /// Gives the names in a language, or the English ones.
    fn names_in(&self, language: &str) -> &Names {
        self.names.get(language).unwrap_or(&self.names["en"])
    }

    /// Gives how well the category has all the words: 3 for each that starts its code or a name, 2 for a synonym, 1 for its explanation.
    /// None: it does not have one of them.
    fn grade(&self, words: &[String], language: &str) -> Option<u32> {
        let starts = |text: &str, word: &str| text.to_lowercase().split(|character: char| !character.is_alphanumeric()).any(|part| part.starts_with(word));
        let sides = [&self.names["en"], self.names_in(language)];
        words.iter().try_fold(0, |sum, word| {
            let has = |text: &str| starts(text, word) || text.to_lowercase() == *word;
            let grade = if has(&self.code) || sides.iter().any(|names| has(&names.category) || has(&names.subcategory)) {
                3
            } else if sides.iter().any(|names| names.synonyms.iter().any(|synonym| has(synonym))) {
                2
            } else if self.explanation.as_deref().is_some_and(has) {
                1
            } else {
                return None;
            };
            Some(sum + grade)
        })
    }
}

#[cfg(test)]
#[path = "sound_categories_tests.rs"]
mod tests;
