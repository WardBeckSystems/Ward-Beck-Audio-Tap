// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The search for takes (WardBeckSystems/WBSps.ca-Site-building-tools#151): words, category, tempo, key, code and date in one
//! question. A take has to meet each part of it. The answer has the best take first, says why each one is there, and names the samples to listen to.
//!
//! A grade goes from 0 to 1. The grade of a take is the mean over the parts of the question:
//!
//! | Part | 1 is | Less is |
//! |---|---|---|
//! | words | the text that fits best (BM25 (Best Match 25), as SQLite counts it) | another text, in proportion |
//! | category | the category itself | one inside it |
//! | tempo | the same number | another one within the tolerance; a tempo that was heard, by its confidence; its half or double |
//! | key | a declared key | a key that was heard, by its confidence |
//! | code | the whole code | a code that starts with it |
//! | date | a day in the range | |
//!
//! A tempo or a key that was heard counts only where nobody declared one.

use crate::entry::EntryRow;
use crate::error::{refused, Result};
use crate::search::query_of;
use crate::shared::is_date;
use crate::sound_categories;
use crate::store::{data_type_of, role_of, uuid_of, Store};
use crate::types::music::{key_name, read_key, Mode};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// The most takes in one answer.
const MOST_TAKES: u32 = 200;
/// How far a tempo may be from the one that is looked for, in percent, when the question does not say it.
const TEMPO_TOLERANCE: f64 = 3.0;
/// The grade of a tempo that was heard at half or at double the one that is looked for. Why: the ear of the program cannot tell them apart.
const OTHER_OCTAVE: f64 = 0.5;
/// The most different words of one question. Why: each is a search of its own, and the catalogue waits for it.
const MOST_WORDS: usize = 16;
/// The most reasons that one part of the question gives for one take.
const MOST_REASONS: usize = 5;

/// What to look for. What is absent does not matter.
#[derive(Debug, Clone, Default)]
pub struct TakeQuery {
    /// The starts of words. Each one is in some text of the take; they need not be in the same text.
    pub words: Option<String>,
    /// A category by its code (`AIRBlow`), its name (`AIR-BLOW`, `AIR`, `Music`) or its link.
    pub category: Option<String>,
    /// In beats per minute.
    pub tempo: Option<f64>,
    /// In percent.
    pub tempo_tolerance: Option<f64>,
    /// `F# minor`, `Gbm`, or `F#` for both modes.
    pub key: Option<String>,
    /// An identifier, or its start. Spaces, hyphens and capitals do not count.
    pub code: Option<String>,
    /// The first and the last day, `2026-12-30`. One of them alone is an open range.
    pub first_day: Option<String>,
    pub last_day: Option<String>,
    /// Which date: `created`, `issued`.
    pub date_kind: Option<String>,
    /// The most takes to give; 0 is 50.
    pub limit: u32,
    pub offset: u32,
}

/// Why a take is in the answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reason {
    /// The part of the question: `words`, `category`, `tempo`, `key`, `code`, `date`.
    pub part: &'static str,
    pub grade: f64,
    /// What fits. Null: it is private, or has the name of a person who did not agree to be named.
    pub text: Option<String>,
    /// The value in the catalogue. Null: it is no value there, because it was heard in the file or is the UUID (Universally Unique Identifier).
    pub data_type: Option<String>,
    pub entry_id: Option<i64>,
    /// Only of what was heard in the file: how sure that is.
    pub confidence: Option<f64>,
}

/// The samples to listen to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Audition {
    pub uuid: String,
    pub first_sample: i64,
    /// The last one is played too. Null: the length of the recording is not known.
    pub last_sample: Option<i64>,
    /// Null: not known.
    pub sample_rate: Option<i64>,
    /// True: it is the place on the timeline that has the text. False: it is the whole recording.
    pub is_part: bool,
}

/// One take that was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Take {
    pub uuid: String,
    pub grade: f64,
    /// The first title, when it has one.
    pub title: Option<String>,
    pub reasons: Vec<Reason>,
    pub audition: Audition,
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Takes {
    /// How many takes fit in all.
    pub count: usize,
    pub takes: Vec<Take>,
}

/// The takes that meet one part of the question: the grade, and why.
type Matches = HashMap<String, (f64, Vec<Reason>)>;

/// Adds a reason to the take. The best reason is the grade.
fn add_reason(matches: &mut Matches, uuid: String, reason: Reason) {
    let (grade, reasons) = matches.entry(uuid).or_default();
    *grade = grade.max(reason.grade);
    reasons.push(reason);
}

/// Gives a value of the catalogue as a reason.
fn reason(part: &'static str, grade: f64, text: String, data_type: &str, entry_id: i64) -> Reason {
    Reason { part, grade, text: Some(text), data_type: Some(data_type.into()), entry_id: Some(entry_id), confidence: None }
}

/// Gives what was heard in the file as a reason. Even a sure one is a little below what a person declared.
fn heard_reason(part: &'static str, grade: f64, text: String, confidence: f64) -> Reason {
    Reason { part, grade: grade * (0.4 + 0.5 * confidence), text: Some(text), data_type: None, entry_id: None, confidence: Some(confidence) }
}

/// Gives letters and digits only, as capitals. Why: `CA-X12` and `ca x12` are the same code.
fn bare(text: &str) -> String {
    text.chars().filter(|character| character.is_alphanumeric()).flat_map(char::to_uppercase).collect()
}

// ── the parts of the question ────────────────────────────────────────────────────────────────────────────────────────

/// Finds the takes that have one word.
fn with_word(connection: &Connection, query: &str) -> Result<Matches> {
    let mut statement = connection.prepare(
        "SELECT asset_uuid, entry_id, data_type, search_line.content, search_index.rank
         FROM search_index JOIN search_line ON line_id = search_index.rowid JOIN entry USING (entry_id)
         WHERE search_index MATCH ?1 ORDER BY search_index.rank, line_id",
    )?;
    let mut rows = statement.query([query])?;
    let (mut matches, mut best) = (Matches::new(), None);
    while let Some(row) = rows.next()? {
        // The rank is below 0, and the lowest is the best.
        let rank = -row.get::<_, f64>(4)?;
        let best = *best.get_or_insert(rank);
        let grade = if best > 0.0 { (rank / best).clamp(0.0, 1.0) } else { 1.0 };
        let uuid: String = row.get(0)?;
        // The first texts of a take are its best ones: a thousand captions with the word say no more.
        if matches.get(&uuid).is_none_or(|(_, reasons): &(f64, Vec<Reason>)| reasons.len() < MOST_REASONS) {
            add_reason(&mut matches, uuid, reason("words", grade, row.get(3)?, &row.get::<_, String>(2)?, row.get(1)?));
        }
    }
    Ok(matches)
}

/// Finds the takes that have every word, each in any of their texts.
fn with_words(connection: &Connection, words: &str) -> Result<Matches> {
    // A word that is there two times asks nothing more.
    let queries: BTreeSet<String> = words.split_whitespace().filter_map(query_of).collect();
    if queries.is_empty() {
        return refused("words: a word to look for");
    }
    if queries.len() > MOST_WORDS {
        return refused(format!("words: at most {MOST_WORDS}, each one is a search"));
    }
    let count = queries.len() as f64;
    let mut all: Option<Matches> = None;
    for query in &queries {
        let mut found = with_word(connection, query)?;
        all = Some(match all {
            None => found,
            Some(before) => before
                .into_iter()
                .filter_map(|(uuid, (grade, mut reasons))| {
                    let (more, others) = found.remove(&uuid)?;
                    reasons.extend(others);
                    Some((uuid, (grade + more, reasons)))
                })
                .collect(),
        });
    }
    let mut all = all.unwrap_or_default();
    for (grade, reasons) in all.values_mut() {
        *grade /= count;
        reasons.sort_by(|one, other| other.grade.total_cmp(&one.grade));
        // Two words in one text are one reason.
        let mut seen = Vec::new();
        reasons.retain(|reason| {
            let text = (reason.entry_id, reason.text.clone());
            let is_new = !seen.contains(&text);
            seen.push(text);
            is_new
        });
    }
    Ok(all)
}

/// Gives how well a term fits the category that is looked for. None: it does not.
fn category_grade(wanted: &str, label: Option<&str>, link: Option<&str>) -> Option<f64> {
    let code = link.and_then(|link| link.rsplit_once('#')).map(|(_, code)| code);
    if wanted.contains(':') {
        let link = link?;
        // `…#3.1.1` has `…#3.1.1.10` in it.
        return if link == wanted { Some(1.0) } else { link.strip_prefix(wanted).is_some_and(|rest| rest.starts_with('.')).then_some(0.8) };
    }
    let wanted = bare(wanted);
    if [label, code].into_iter().flatten().any(|name| bare(name) == wanted) {
        return Some(1.0);
    }
    let whole = link.filter(|link| sound_categories::is_ours(link)).and(label)?.split_once('-')?.0;
    (bare(whole) == wanted).then_some(0.8)
}

/// Finds the takes in a category: a genre or another type, a topic, a theme, or a subject that is the term of a vocabulary.
fn in_category(connection: &Connection, wanted: &str) -> Result<Matches> {
    if bare(wanted).is_empty() {
        return refused("category: a code, a name or a link");
    }
    let mut statement = connection.prepare(
        "SELECT asset_uuid, entry_id, data_type, label, entry_term.link FROM entry_term JOIN entry USING (entry_id) WHERE data_type = 'types' AND field = 'term'
         UNION ALL
         SELECT asset_uuid, entry_id, data_type, label, entry_term.link FROM entry_term JOIN entry USING (entry_id) JOIN subject USING (entry_id) WHERE field = 'type' AND kind <> 'subject'
         UNION ALL
         SELECT asset_uuid, entry.entry_id, data_type, content, subject.link FROM subject JOIN entry ON entry.entry_id = subject.entry_id LEFT JOIN entry_text ON entry_text.entry_id = subject.entry_id AND field = 'subject' WHERE kind = 'subject' AND subject.link IS NOT NULL",
    )?;
    let (mut rows, mut matches) = (statement.query([])?, Matches::new());
    while let Some(row) = rows.next()? {
        let (label, link): (Option<String>, Option<String>) = (row.get(3)?, row.get(4)?);
        if let Some(grade) = category_grade(wanted.trim(), label.as_deref(), link.as_deref()) {
            add_reason(&mut matches, row.get(0)?, reason("category", grade, label.or(link).unwrap_or_default(), &row.get::<_, String>(2)?, row.get(1)?));
        }
    }
    Ok(matches)
}

/// Finds the takes with a tempo near `wanted`.
fn at_tempo(connection: &Connection, wanted: f64, tolerance: f64) -> Result<Matches> {
    if !(wanted > 0.0 && wanted.is_finite() && (0.0..=50.0).contains(&tolerance)) {
        return refused("tempo is in beats per minute, and its tolerance is from 0 to 50 percent");
    }
    // At the edge of the tolerance the grade is a half. A tolerance of 0 still takes what is rounded to the same number.
    let near = |tempo: f64, wanted: f64| Some((tempo / wanted - 1.0).abs() * 100.0 / tolerance.max(0.01)).filter(|far| *far <= 1.0).map(|far| 1.0 - 0.5 * far);
    let text = |tempo: f64| format!("{tempo:.1} beats per minute");
    let mut matches = Matches::new();
    let mut statement = connection.prepare("SELECT asset_uuid, entry_id, tempo FROM music JOIN entry USING (entry_id) WHERE tempo IS NOT NULL")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let tempo = row.get(2)?;
        if let Some(grade) = near(tempo, wanted) {
            add_reason(&mut matches, row.get(0)?, reason("tempo", grade, text(tempo), "music", row.get(1)?));
        }
    }
    let mut statement = connection.prepare("SELECT asset_uuid, tempo, tempo_confidence FROM music_heard WHERE tempo IS NOT NULL AND asset_uuid NOT IN (SELECT asset_uuid FROM music JOIN entry USING (entry_id) WHERE tempo IS NOT NULL)")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let tempo = row.get(1)?;
        let other_octave = || near(tempo * 2.0, wanted).or_else(|| near(tempo / 2.0, wanted)).map(|grade| grade * OTHER_OCTAVE);
        if let Some(grade) = near(tempo, wanted).or_else(other_octave) {
            add_reason(&mut matches, row.get(0)?, heard_reason("tempo", grade, text(tempo), row.get(2)?));
        }
    }
    Ok(matches)
}

/// Finds the takes in a key. `Gb minor` finds `F# minor`: it is the same key on a keyboard.
fn in_key(connection: &Connection, wanted: &str) -> Result<Matches> {
    let Some((note, mode)) = read_key(wanted) else { return refused("key is a note with or without a mode: F# minor, Bbm, C") };
    let mode = mode.map(Mode::name);
    let mut matches = Matches::new();
    let mut statement = connection.prepare("SELECT asset_uuid, entry_id, tonic, mode FROM music JOIN entry USING (entry_id) WHERE note = ?1 AND (?2 IS NULL OR mode = ?2)")?;
    let mut rows = statement.query((note as i64, mode))?;
    while let Some(row) = rows.next()? {
        let text = format!("{} {}", row.get::<_, String>(2)?, row.get::<_, String>(3)?);
        add_reason(&mut matches, row.get(0)?, reason("key", 1.0, text, "music", row.get(1)?));
    }
    let mut statement = connection.prepare("SELECT asset_uuid, mode, key_confidence FROM music_heard WHERE note = ?1 AND (?2 IS NULL OR mode = ?2) AND asset_uuid NOT IN (SELECT asset_uuid FROM music JOIN entry USING (entry_id) WHERE note IS NOT NULL)")?;
    let mut rows = statement.query((note as i64, mode))?;
    while let Some(row) = rows.next()? {
        let mode = if row.get::<_, String>(1)? == Mode::Minor.name() { Mode::Minor } else { Mode::Major };
        add_reason(&mut matches, row.get(0)?, heard_reason("key", 1.0, key_name(note, mode), row.get(2)?));
    }
    Ok(matches)
}

/// Finds the takes with an identifier, or with one that starts with `wanted`.
fn with_code(connection: &Connection, wanted: &str) -> Result<Matches> {
    let mut matches = Matches::new();
    if let Ok(uuid) = uuid_of(wanted) {
        let is_known = connection.query_row("SELECT 1 FROM asset WHERE uuid = ?1", [&uuid], |_| Ok(())).optional()?.is_some();
        if is_known {
            add_reason(&mut matches, uuid.clone(), Reason { part: "code", grade: 1.0, text: Some(uuid), data_type: None, entry_id: None, confidence: None });
        }
    }
    let wanted = bare(wanted);
    if wanted.is_empty() {
        return refused("code: an identifier, or its start");
    }
    let mut statement = connection.prepare("SELECT asset_uuid, entry_id, value FROM identifier JOIN entry USING (entry_id)")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let value: String = row.get(2)?;
        let code = bare(&value);
        if code.starts_with(&wanted) {
            // Half for its start alone, and more the more of the code it is.
            let grade = if code == wanted { 1.0 } else { 0.5 + 0.4 * wanted.len() as f64 / code.len() as f64 };
            add_reason(&mut matches, row.get(0)?, reason("code", grade, value, "identifiers", row.get(1)?));
        }
    }
    Ok(matches)
}

/// Finds the takes with a date in the range. A year is all its days. A broadcast day counts like the date beside it.
fn on_days(connection: &Connection, query: &TakeQuery) -> Result<Matches> {
    let day = |day: &Option<String>, otherwise: &str| match day {
        Some(day) if !is_date(day) || day.len() != 10 => refused(format!("{day:?} is not a day in the form 2026-12-30")),
        Some(day) => Ok(day.clone()),
        None => Ok(otherwise.into()),
    };
    let (first, last) = (day(&query.first_day, "0000-01-01")?, day(&query.last_day, "9999-12-31")?);
    if first > last {
        return refused("the first day is after the last one");
    }
    let mut statement = connection.prepare(
        "WITH item AS (
             SELECT asset_uuid, entry_id, kind, broadcast_day,
                    substr(coalesce(date, start_date, substr(year, 1, 4) || '-01-01', substr(start_year, 1, 4) || '-01-01'), 1, 10) AS first,
                    substr(coalesce(date, end_date, substr(end_year, 1, 4) || '-12-31', start_date, substr(year, 1, 4) || '-12-31', substr(start_year, 1, 4) || '-12-31'), 1, 10) AS last
             FROM asset_date JOIN entry USING (entry_id) JOIN entry_dates USING (entry_id) WHERE field = 'dates'
         )
         SELECT asset_uuid, entry_id, kind, first, last, broadcast_day FROM item
         WHERE (?3 IS NULL OR kind = ?3) AND ((first <= ?2 AND last >= ?1) OR broadcast_day BETWEEN ?1 AND ?2)",
    )?;
    let mut rows = statement.query((&first, &last, &query.date_kind))?;
    let mut matches = Matches::new();
    while let Some(row) = rows.next()? {
        let (kind, first, last, broadcast_day): (String, Option<String>, Option<String>, Option<String>) = (row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?);
        let (first, last) = (first.unwrap_or_default(), last.unwrap_or_default());
        let days = if first == last { first } else { format!("{first} to {last}") };
        let text = [Some(format!("{kind} {days}")), broadcast_day.map(|day| format!("broadcast day {day}"))].into_iter().flatten().collect::<Vec<_>>().join(", ");
        add_reason(&mut matches, row.get(0)?, reason("date", 1.0, text, "dates", row.get(1)?));
    }
    Ok(matches)
}

/// Gives the matches of each part of the question that is there.
fn parts_of(connection: &Connection, query: &TakeQuery) -> Result<Vec<Matches>> {
    let mut parts = Vec::new();
    if let Some(code) = &query.code {
        parts.push(with_code(connection, code)?);
    }
    if let Some(category) = &query.category {
        parts.push(in_category(connection, category)?);
    }
    if let Some(words) = &query.words {
        parts.push(with_words(connection, words)?);
    }
    if let Some(key) = &query.key {
        parts.push(in_key(connection, key)?);
    }
    if let Some(tempo) = query.tempo {
        parts.push(at_tempo(connection, tempo, query.tempo_tolerance.unwrap_or(TEMPO_TOLERANCE))?);
    }
    if query.first_day.is_some() || query.last_day.is_some() {
        parts.push(on_days(connection, query)?);
    }
    if parts.is_empty() {
        return refused("a search has words, category, tempo, key, code, first_day or last_day");
    }
    Ok(parts)
}

// ── the takes of the answer ──────────────────────────────────────────────────────────────────────────────────────────

/// Tells whether `text` is a name of a person in `value` who did not agree to be named.
fn is_private_name(value: &Value, text: &str) -> bool {
    match value {
        Value::Array(values) => values.iter().any(|value| is_private_name(value, text)),
        Value::Object(fields) => {
            let is_private = fields.get("who").is_some_and(|who| who == "person") && fields.get("agreed") != Some(&Value::Bool(true));
            let has_name = |names: &Value| names.as_array().into_iter().flatten().any(|name| name["text"] == *text);
            (is_private && fields.get("names").is_some_and(has_name)) || fields.values().any(|value| is_private_name(value, text))
        }
        _ => false,
    }
}

/// Reads the value of a reason: it takes a private text out, and gives the place on the timeline when the value has one.
fn look_at(connection: &Connection, reason: &mut Reason) -> Result<Option<Value>> {
    let (Some(data_type), Some(entry)) = (&reason.data_type, reason.entry_id) else { return Ok(None) };
    let data_type = data_type_of(data_type)?;
    let value = (data_type.load)(&EntryRow { connection, entry })?;
    // Tempo and key stay in the catalogue because EBUCore has no place for them, not because they are private.
    let is_private = reason.part != "tempo" && reason.part != "key" && data_type.name != "music" && !(data_type.may_leave)(&value);
    if is_private || reason.text.as_deref().is_some_and(|text| is_private_name(&value, text)) {
        reason.text = None;
    }
    Ok(value.get("position").filter(|position| position.is_object()).cloned())
}

/// Gives the samples of the whole recording, as its file says them.
fn whole(connection: &Connection, uuid: &str) -> Result<Audition> {
    let sql = "SELECT duration_units, coalesce(duration_rate, sampling_rate) FROM technical_format JOIN entry USING (entry_id) JOIN value_source USING (source_id)
               WHERE asset_uuid = ?1 AND (duration_rate = sampling_rate OR duration_units IS NULL) ORDER BY duration_units IS NULL, kind <> 'file', position LIMIT 1";
    let (count, sample_rate): (Option<i64>, Option<i64>) = connection.query_row(sql, [uuid], |row| Ok((row.get(0)?, row.get(1)?))).optional()?.unwrap_or_default();
    Ok(Audition { uuid: uuid.into(), first_sample: 0, last_sample: count.filter(|count| *count > 0).map(|count| count - 1), sample_rate, is_part: false })
}

/// Gives the samples of a place on the timeline. A marker with no duration goes to the end. None: it is not in the recording.
fn part_of(whole: &Audition, position: &Value) -> Option<Audition> {
    let (first_sample, sample_rate) = (position["sample"].as_i64()?, position["sample_rate"].as_i64()?);
    // Samples of another rate are another place in this file.
    if whole.sample_rate.is_some_and(|rate| rate != sample_rate) || whole.last_sample.is_some_and(|last| first_sample > last) {
        return None;
    }
    let end = position["duration_samples"].as_i64().map(|duration| first_sample + duration - 1);
    let last_sample = [end, whole.last_sample].into_iter().flatten().min();
    Some(Audition { uuid: whole.uuid.clone(), first_sample, last_sample, sample_rate: Some(sample_rate), is_part: true })
}

/// Makes the take of the answer.
fn take_of(connection: &Connection, uuid: String, grade: f64, mut reasons: Vec<Reason>) -> Result<Take> {
    let whole = whole(connection, &uuid)?;
    let mut part = None;
    for reason in &mut reasons {
        let position = look_at(connection, reason)?;
        part = part.or_else(|| part_of(&whole, &position?));
    }
    let title = "SELECT content FROM entry_text JOIN entry USING (entry_id) WHERE asset_uuid = ?1 AND data_type = 'titles' AND field = 'title' ORDER BY entry.position, entry_text.position LIMIT 1";
    let title = connection.query_row(title, [&uuid], |row| row.get(0)).optional()?;
    Ok(Take { uuid, grade, title, reasons, audition: part.unwrap_or(whole) })
}

impl Store {
    /// Gives the takes that meet every part of the question, the best first. Of two equal ones the last changed one is first.
    pub fn find_takes(&self, query: &TakeQuery) -> Result<Takes> {
        self.read(|transaction| {
            let mut parts = parts_of(transaction, query)?;
            let count = parts.len() as f64;
            let first = parts.remove(0);
            let mut found = Vec::new();
            for (uuid, (mut grade, mut reasons)) in first {
                let others: Vec<_> = parts.iter_mut().filter_map(|part| part.remove(&uuid)).collect();
                if others.len() < parts.len() {
                    continue;
                }
                for (more, other_reasons) in others {
                    grade += more;
                    reasons.extend(other_reasons.into_iter().take(MOST_REASONS));
                }
                let changed_at: String = transaction.query_row("SELECT changed_at FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?;
                found.push((grade / count, changed_at, uuid, reasons));
            }
            found.sort_by(|one, other| other.0.total_cmp(&one.0).then_with(|| other.1.cmp(&one.1)).then_with(|| one.2.cmp(&other.2)));
            let limit = if query.limit == 0 { 50 } else { query.limit.min(MOST_TAKES) };
            let count = found.len();
            let shown = found.into_iter().skip(query.offset as usize).take(limit as usize);
            let takes = shown.map(|(grade, _, uuid, reasons)| take_of(transaction, uuid, grade, reasons)).collect::<Result<_>>()?;
            Ok(Takes { count, takes })
        })
    }

    /// Gives the samples of a whole recording.
    pub fn audition(&self, uuid: &str) -> Result<Audition> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            role_of(transaction, &uuid)?;
            whole(transaction, &uuid)
        })
    }
}

#[cfg(test)]
#[path = "take_search_tests.rs"]
mod tests;
