// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shapes that many EBUCore data types share: text with its language, a term of a vocabulary, and dates. Each has its
//! check, its place in the database (the entry_… tables) and its form in XML (Extensible Markup Language).

use crate::entry::EntryRow;
use crate::xml::{attribute_of, language_of, text_of, Element};
use roxmltree::Node;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// The longest text of one value, in bytes.
const LONGEST_TEXT: usize = 200_000;
/// The most languages that one text is in. Why: each is compared with all before it.
const MOST_LANGUAGES: usize = 200;

/// Checks text that a person wrote: not empty, not too long, and only characters that XML can hold.
pub fn check_text(what: &str, text: &str) -> Result<(), String> {
    let forbidden = |character: char| (character.is_control() && !matches!(character, '\n' | '\t')) || matches!(character, '\u{FFFE}' | '\u{FFFF}');
    if text.trim().is_empty() {
        Err(format!("{what} is empty"))
    } else if text.len() > LONGEST_TEXT {
        Err(format!("{what} is longer than {LONGEST_TEXT} bytes"))
    } else if text.chars().any(forbidden) {
        Err(format!("{what} has a control character"))
    } else {
        Ok(())
    }
}

/// Checks text that may be absent.
pub fn check_optional(what: &str, text: &Option<String>) -> Result<(), String> {
    text.as_ref().map_or(Ok(()), |text| check_text(what, text))
}

/// Checks a language tag by its shape (BCP (Best Current Practice) 47): `en`, `fr-CA`.
pub fn check_language(language: &Option<String>) -> Result<(), String> {
    let good = |tag: &str| {
        let mut parts = tag.split('-');
        let first = parts.next().unwrap_or_default();
        (2..=8).contains(&first.len()) && first.bytes().all(|byte| byte.is_ascii_alphabetic()) && parts.all(|part| (1..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    };
    match language {
        Some(tag) if !good(tag) => Err(format!("language {tag:?} is not a language tag such as en or fr-CA")),
        _ => Ok(()),
    }
}

/// Checks a link: an absolute address with no spaces, such as https://… or urn:….
pub fn check_link(what: &str, link: &Option<String>) -> Result<(), String> {
    let good = |link: &str| link.split_once(':').is_some_and(|(scheme, rest)| scheme.starts_with(|letter: char| letter.is_ascii_alphabetic()) && scheme.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte)) && !rest.is_empty()) && !link.contains(|character: char| character.is_whitespace() || character.is_control() || "<>\"{}|\\^`".contains(character));
    match link {
        Some(link) if !good(link) => Err(format!("{what} {link:?} is not a link such as https://… or urn:…")),
        _ => Ok(()),
    }
}

/// Reads a link from an attribute. One that is not a link is told and left out, and the value around it stays.
pub fn read_link(node: Node, name: &str, not_read: &mut Vec<String>) -> Option<String> {
    let link = attribute_of(node, name);
    if check_link(name, &link).is_err() {
        not_read.push(format!("{}: {name} is not a link such as https://… or urn:…", node.tag_name().name()));
        return None;
    }
    link
}

// ── text with its language ───────────────────────────────────────────────────────────────────────────────────────────

/// Text and its language. No language: nobody declared one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageText {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub text: String,
}

impl LanguageText {
    /// Gives text with no language, for the search.
    pub fn plain(text: &str) -> LanguageText {
        LanguageText { language: None, text: text.into() }
    }

    /// Checks a list: at least one text, and one for each language.
    pub fn check_list(what: &str, texts: &[LanguageText]) -> Result<(), String> {
        if texts.is_empty() {
            return Err(format!("{what} needs a text"));
        }
        if texts.len() > MOST_LANGUAGES {
            return Err(format!("{what} has more than {MOST_LANGUAGES} texts"));
        }
        for (position, text) in texts.iter().enumerate() {
            check_text(what, &text.text)?;
            check_language(&text.language)?;
            let same = |other: &LanguageText| other.language.as_deref().map(str::to_ascii_lowercase) == text.language.as_deref().map(str::to_ascii_lowercase);
            if texts[..position].iter().any(same) {
                return Err(format!("{what} has two texts in the language {}", text.language.as_deref().unwrap_or("(not declared)")));
            }
        }
        Ok(())
    }

    /// Gives `name` with this text and its xml:lang.
    pub fn to_xml(&self, name: &str) -> Element {
        Element::new(name).attribute("xml:lang", self.language.as_ref()).text(&self.text)
    }

    /// Reads an element that holds text. None: it is empty.
    pub fn from_xml(node: Node) -> Option<LanguageText> {
        text_of(node).map(|text| LanguageText { language: language_of(node), text })
    }
}

// ── a term of a vocabulary ───────────────────────────────────────────────────────────────────────────────────────────

/// A term of a controlled vocabulary: the link that resolves to it, and the label that a person reads. It is each of the
/// attribute groups typeGroup, statusGroup and formatGroup of EBUCore.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Term {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thesaurus: Option<String>,
}

impl Term {
    pub fn check(what: &str, term: &Option<Term>) -> Result<(), String> {
        let Some(term) = term else { return Ok(()) };
        if term.label.is_none() && term.link.is_none() {
            return Err(format!("{what} needs a label or a link"));
        }
        for text in [&term.label, &term.definition, &term.source, &term.namespace, &term.thesaurus] {
            check_optional(what, text)?;
        }
        check_link(&format!("the link of {what}"), &term.link)?;
        check_language(&term.language)
    }

    /// Adds the term to `element` as attributes: typeLabel, typeLink … for the prefix `type`.
    pub fn to_xml(term: &Option<Term>, prefix: &str, mut element: Element) -> Element {
        for (ending, value) in term.iter().flat_map(Term::fields) {
            element = element.attribute(&format!("{prefix}{ending}"), value.as_ref());
        }
        element
    }

    /// Reads the term with this prefix from the attributes of `node`. None: it has no such attribute.
    pub fn from_xml(node: Node, prefix: &str) -> Option<Term> {
        let read = |ending: &str| attribute_of(node, &format!("{prefix}{ending}"));
        let term = Term { label: read("Label"), definition: read("Definition"), link: read("Link"), source: read("Source"), namespace: read("Namespace"), language: read("Language"), thesaurus: read("Thesaurus") };
        (term != Term::default()).then_some(term)
    }

    /// Gives each field with the end of its attribute name, in the order of the columns of entry_term.
    fn fields(&self) -> [(&'static str, &Option<String>); 7] {
        [("Label", &self.label), ("Definition", &self.definition), ("Link", &self.link), ("Source", &self.source), ("Namespace", &self.namespace), ("Language", &self.language), ("Thesaurus", &self.thesaurus)]
    }

    /// Gives the label for the search, in the language of the term.
    pub fn search_line(term: &Option<Term>) -> Option<LanguageText> {
        let term = term.as_ref()?;
        Some(LanguageText { language: term.language.clone(), text: term.label.clone()? })
    }
}

// ── dates ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/// The attribute group dateGroup of EBUCore: when something applies. Dates are ISO (International Organization for
/// Standardization) 8601: `2026-12-30`; times are `23:15:00`, with `Z` or `-05:00` when the zone is known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Dates {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
}

/// Gives the number that `text` is, when it has exactly `digits` digits.
fn number_of(text: &str, digits: usize) -> Option<u32> {
    (text.len() == digits && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

/// Splits a time zone from the end of `text`: `Z`, `+01:00`. None: the zone is wrong.
fn without_zone(text: &str) -> Option<&str> {
    if let Some(rest) = text.strip_suffix('Z') {
        return Some(rest);
    }
    let Some(at) = text.len().checked_sub(6).filter(|at| text.is_char_boundary(*at)) else { return Some(text) };
    let (rest, zone) = text.split_at(at);
    let Some(zone) = zone.strip_prefix(['+', '-']) else { return Some(text) };
    let Some((hours, minutes)) = zone.split_once(':') else { return Some(text) };
    let minutes_from_zero = number_of(hours, 2)? * 60 + number_of(minutes, 2).filter(|minutes| *minutes < 60)?;
    (minutes_from_zero <= 14 * 60).then_some(rest)
}

/// Tells whether `text` is a day that exists, as `2026-12-30`, with or without a zone.
pub fn is_date(text: &str) -> bool {
    let Some(day) = without_zone(text) else { return false };
    let parts: Vec<&str> = day.split('-').collect();
    let [year, month, day] = parts[..] else { return false };
    let (Some(year), Some(month), Some(day)) = (number_of(year, 4).filter(|year| *year > 0), number_of(month, 2), number_of(day, 2)) else { return false };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Tells whether `text` is a time of day, as `23:15:00` or `23:15:00.250-05:00`.
pub fn is_time(text: &str) -> bool {
    let Some(time) = without_zone(text) else { return false };
    let (whole, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let parts: Vec<&str> = whole.split(':').collect();
    let [hours, minutes, seconds] = parts[..] else { return false };
    let below = |text: &str, limit: u32| number_of(text, 2).is_some_and(|number| number < limit);
    below(hours, 24) && below(minutes, 60) && below(seconds, 60) && !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit())
}

impl Dates {
    /// Gives each field with its attribute in EBUCore, in the order of the columns of entry_dates.
    fn fields(&self) -> [(&'static str, &Option<String>); 10] {
        [
            ("year", &self.year), ("date", &self.date), ("time", &self.time),
            ("startYear", &self.start_year), ("startDate", &self.start_date), ("startTime", &self.start_time),
            ("endYear", &self.end_year), ("endDate", &self.end_date), ("endTime", &self.end_time), ("period", &self.period),
        ]
    }

    pub fn check(what: &str, dates: &Option<Dates>) -> Result<(), String> {
        let Some(dates) = dates else { return Ok(()) };
        if *dates == Dates::default() {
            return Err(format!("{what} needs a date"));
        }
        for (name, value) in dates.fields() {
            let Some(value) = value else { continue };
            let good = match name {
                "period" => check_text(what, value).is_ok(),
                name if name.to_ascii_lowercase().ends_with("year") => number_of(value, 4).is_some_and(|year| year > 0),
                name if name.to_ascii_lowercase().ends_with("date") => is_date(value),
                _ => is_time(value),
            };
            if !good {
                return Err(format!("{what}: {name} {value:?} is not in the form 2026, 2026-12-30 or 23:15:00-05:00"));
            }
        }
        match (&dates.start_date, &dates.end_date) {
            // The day without its zone compares as text.
            (Some(start), Some(end)) if start[..10] > end[..10] => Err(format!("{what} ends before it starts")),
            _ => Ok(()),
        }
    }

    pub fn to_xml(dates: &Option<Dates>, mut element: Element) -> Element {
        for (name, value) in dates.iter().flat_map(Dates::fields) {
            element = element.attribute(name, value.as_ref());
        }
        element
    }

    pub fn from_xml(node: Node) -> Option<Dates> {
        let read = |name: &str| attribute_of(node, name);
        let dates = Dates {
            year: read("year"), date: read("date"), time: read("time"),
            start_year: read("startYear"), start_date: read("startDate"), start_time: read("startTime"),
            end_year: read("endYear"), end_date: read("endDate"), end_time: read("endTime"), period: read("period"),
        };
        (dates != Dates::default()).then_some(dates)
    }
}

// ── the database ─────────────────────────────────────────────────────────────────────────────────────────────────────

impl EntryRow<'_> {
    /// Keeps the texts of `field`.
    pub fn save_texts(&self, field: &str, texts: &[LanguageText]) -> rusqlite::Result<()> {
        for (position, text) in (0i64..).zip(texts) {
            self.connection.execute("INSERT INTO entry_text VALUES (?1, ?2, ?3, ?4, ?5)", (self.entry, field, position, &text.language, &text.text))?;
        }
        Ok(())
    }

    pub fn load_texts(&self, field: &str) -> rusqlite::Result<Vec<LanguageText>> {
        let mut statement = self.connection.prepare("SELECT language, content FROM entry_text WHERE entry_id = ?1 AND field = ?2 ORDER BY position")?;
        let texts = statement.query_map((self.entry, field), |row| Ok(LanguageText { language: row.get(0)?, text: row.get(1)? }))?.collect();
        texts
    }

    /// Keeps the term of `field`, when there is one.
    pub fn save_term(&self, field: &str, term: &Option<Term>) -> rusqlite::Result<()> {
        let Some(term) = term else { return Ok(()) };
        let sql = "INSERT INTO entry_term VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        self.connection.execute(sql, (self.entry, field, &term.label, &term.definition, &term.link, &term.source, &term.namespace, &term.language, &term.thesaurus))?;
        Ok(())
    }

    pub fn load_term(&self, field: &str) -> rusqlite::Result<Option<Term>> {
        let mut statement = self.connection.prepare("SELECT label, definition, link, source, namespace, language, thesaurus FROM entry_term WHERE entry_id = ?1 AND field = ?2")?;
        statement
            .query_row((self.entry, field), |row| Ok(Term { label: row.get(0)?, definition: row.get(1)?, link: row.get(2)?, source: row.get(3)?, namespace: row.get(4)?, language: row.get(5)?, thesaurus: row.get(6)? }))
            .optional()
    }

    /// Keeps the dates of `field`, when there are any.
    pub fn save_dates(&self, field: &str, dates: &Option<Dates>) -> rusqlite::Result<()> {
        let Some(dates) = dates else { return Ok(()) };
        let sql = "INSERT INTO entry_dates VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
        let [year, date, time, start_year, start_date, start_time, end_year, end_date, end_time, period] = dates.fields().map(|(_, value)| value);
        self.connection.execute(sql, (self.entry, field, year, date, time, start_year, start_date, start_time, end_year, end_date, end_time, period))?;
        Ok(())
    }

    pub fn load_dates(&self, field: &str) -> rusqlite::Result<Option<Dates>> {
        let mut statement = self.connection.prepare("SELECT year, date, time, start_year, start_date, start_time, end_year, end_date, end_time, period FROM entry_dates WHERE entry_id = ?1 AND field = ?2")?;
        let read = |row: &rusqlite::Row| {
            Ok(Dates {
                year: row.get(0)?, date: row.get(1)?, time: row.get(2)?,
                start_year: row.get(3)?, start_date: row.get(4)?, start_time: row.get(5)?,
                end_year: row.get(6)?, end_date: row.get(7)?, end_time: row.get(8)?, period: row.get(9)?,
            })
        };
        statement.query_row((self.entry, field), read).optional()
    }
}
