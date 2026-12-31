// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads a text log in which each value has fixed columns. What stands where is data: a [`Layout`].
//!
//! The two layouts here are written from the documentation of Rivendell (its table of the formats of schedulers). No
//! code of Rivendell was read for them or copied.
//!
//! Each line of the text becomes one line of the log. A line that does not fit the layout becomes an `unknown` line
//! with its number, its text and the reason. A column counts characters, not bytes.

use crate::clock_time::seconds_of;
use crate::written::{Form, Refusal};
use crate::{BroadcastLog, ClockTime, Line, LineKind, MOST_LINES};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// The layout "Rivendell Standard", also used by PowerGold, RadioTraffic.com and Music 1.
pub const RIVENDELL_STANDARD: &str = include_str!("../layouts/rivendell-standard.json");
/// The layout "CounterPoint", also used by WideOrbit Traffic: the standard one with the code of the advertisement.
pub const RIVENDELL_COUNTERPOINT: &str = include_str!("../layouts/rivendell-counterpoint.json");
/// The longest text log, in bytes.
pub const MOST_SOURCE: usize = 4 << 20;
/// The last column that a layout can use.
pub const MOST_COLUMNS: usize = 4096;

const FORM: Form = Form { name: "wbs-fixed-column-layout", version: 1, most_text: 1 << 20 };

/// How the characters of a text log are written. The person who imports it says so: the text does not tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Plain ASCII (American Standard Code for Information Interchange) text is this too.
    Utf8,
    /// ISO (International Organization for Standardization) 8859-1: one byte for each character.
    Latin1,
}

/// Where each value stands in a line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// It becomes the `source_layout` of the log.
    pub name: String,
    pub columns: Vec<Column>,
    /// Words that say what kind of line it is. A line with none of them is an asset.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
    /// The house number is only digits, and at most this many. None: any text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most_house_number_digits: Option<usize>,
    /// Fields that this version does not know. They are kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub field: Field,
    /// The first column of a line is 1.
    pub first_column: usize,
    pub width: usize,
    /// A line in which it is blank is damaged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needed: bool,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// A word that stands alone in a field and gives the kind of the line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub field: Field,
    pub word: String,
    pub kind: LineKind,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// `HH:MM:SS`.
    ScheduledStart,
    /// `HH:MM:SS`.
    ScheduledLength,
    HouseNumber,
    Title,
    Artist,
    ReturnIdentifier,
    EventIdentifier,
    AdvertisingIdentifier,
    RecordingCode,
}

impl Field {
    /// The name in the written layout, for a reason that a person reads.
    fn name(self) -> &'static str {
        match self {
            Field::ScheduledStart => "scheduled_start",
            Field::ScheduledLength => "scheduled_length",
            Field::HouseNumber => "house_number",
            Field::Title => "title",
            Field::Artist => "artist",
            Field::ReturnIdentifier => "return_identifier",
            Field::EventIdentifier => "event_identifier",
            Field::AdvertisingIdentifier => "advertising_identifier",
            Field::RecordingCode => "recording_code",
        }
    }
}

impl Column {
    fn last_column(&self) -> usize {
        self.first_column.saturating_add(self.width).saturating_sub(1)
    }

    fn holds(&self, column: usize) -> bool {
        (self.first_column..=self.last_column()).contains(&column)
    }
}

/// Gives the text of one line. On an error it gives the text byte by byte, so that nothing of it is lost, and the reason.
fn text_of(bytes: &[u8], encoding: Encoding) -> (String, Option<String>) {
    let byte_by_byte = || bytes.iter().copied().map(char::from).collect();
    match (encoding, std::str::from_utf8(bytes)) {
        (Encoding::Latin1, _) => (byte_by_byte(), None),
        (Encoding::Utf8, Ok(text)) => (text.into(), None),
        (Encoding::Utf8, Err(error)) => {
            (byte_by_byte(), Some(format!("byte {} is not UTF-8; each byte is shown as one character of ISO 8859-1", error.valid_up_to() + 1)))
        }
    }
}

fn seconds_in(values: &BTreeMap<Field, String>, field: Field) -> Result<Option<u32>, String> {
    match values.get(&field) {
        Some(text) => seconds_of(text).map(Some).ok_or_else(|| format!("{} is {text:?}, not HH:MM:SS", field.name())),
        None => Ok(None),
    }
}

impl Layout {
    /// Reads a written layout and checks it.
    pub fn read(text: &str) -> Result<Layout, Refusal> {
        let layout: Layout = FORM.read(text)?;
        layout.check()?;
        Ok(layout)
    }

    pub fn write(&self) -> Result<String, Refusal> {
        self.check()?;
        FORM.write(self)
    }

    pub fn check(&self) -> Result<(), Refusal> {
        if self.name.trim().is_empty() || self.columns.is_empty() {
            return Err(Refusal::not_valid("a layout has a name and columns"));
        }
        for (index, column) in self.columns.iter().enumerate() {
            let name = column.field.name();
            if column.first_column == 0 || column.width == 0 || column.last_column() > MOST_COLUMNS {
                return Err(Refusal::not_valid(format!("{name} is not in columns 1 … {MOST_COLUMNS}")));
            }
            for before in &self.columns[..index] {
                if before.field == column.field {
                    return Err(Refusal::not_valid(format!("{name} is there twice")));
                }
                if before.first_column <= column.last_column() && column.first_column <= before.last_column() {
                    return Err(Refusal::not_valid(format!("{name} and {} share a column", before.field.name())));
                }
            }
        }
        for word in &self.words {
            let width = self.columns.iter().find(|column| column.field == word.field).map_or(0, |column| column.width);
            if word.word.trim() != word.word || word.word.is_empty() || word.word.chars().count() > width {
                return Err(Refusal::not_valid(format!("the word {:?} does not fit in {}", word.word, word.field.name())));
            }
            if matches!(word.kind, LineKind::Asset | LineKind::Unknown) {
                return Err(Refusal::not_valid(format!("the word {:?} cannot give this kind of line", word.word)));
            }
        }
        Ok(())
    }

    /// Reads a text log into `header`, a log with no lines. `new_identifier` makes the identifier of each line.
    ///
    /// Only a text that is empty or over a limit is refused as a whole; a damaged line is an `unknown` line. The end of a
    /// line is a line feed, with or without a carriage return before it.
    pub fn read_log(&self, source: &[u8], encoding: Encoding, header: BroadcastLog, mut new_identifier: impl FnMut() -> Uuid) -> Result<BroadcastLog, Refusal> {
        self.check()?;
        if !header.lines.is_empty() || !header.as_run.is_empty() {
            return Err(Refusal::not_valid("the log has lines already; a new import is a new log"));
        }
        if source.len() > MOST_SOURCE {
            return Err(Refusal::TooMany(format!("a text log has at most {MOST_SOURCE} bytes")));
        }
        // The mark that some programs write in front of UTF-8 text is not a part of the first line.
        let source = match encoding {
            Encoding::Utf8 => source.strip_prefix("\u{feff}".as_bytes()).unwrap_or(source),
            Encoding::Latin1 => source,
        };
        if source.is_empty() {
            return Err(Refusal::not_valid("the text log is empty"));
        }
        let mut log = BroadcastLog { source_layout: Some(self.name.clone()), ..header };
        for (bytes, number) in source.strip_suffix(b"\n").unwrap_or(source).split(|byte| *byte == b'\n').zip(1u32..) {
            if log.lines.len() == MOST_LINES {
                return Err(Refusal::TooMany(format!("a log has at most {MOST_LINES} lines")));
            }
            let (text, not_readable) = text_of(bytes.strip_suffix(b"\r").unwrap_or(bytes), encoding);
            let mut line = Line::new(new_identifier(), number, LineKind::Unknown);
            match not_readable.map_or_else(|| self.read_line(&text, &line), Err) {
                Ok(read) => line = read,
                Err(problem) => line.problem = Some(problem),
            }
            line.source_line_number = Some(number);
            line.source_line = Some(text);
            log.lines.push(line);
        }
        log.check()?;
        Ok(log)
    }

    /// Gives the values of a line that are not blank, without the spaces that fill their columns.
    fn values_of(&self, text: &str) -> Result<BTreeMap<Field, String>, String> {
        let characters: Vec<char> = text.chars().collect();
        for (character, column) in characters.iter().zip(1usize..) {
            if character.is_control() {
                return Err(format!("column {column} has a control character"));
            }
            if *character != ' ' && !self.columns.iter().any(|known| known.holds(column)) {
                return Err(format!("column {column} has text, and the layout has nothing there"));
            }
        }
        let mut values = BTreeMap::new();
        for column in &self.columns {
            let value: String = characters.iter().skip(column.first_column - 1).take(column.width).collect();
            let value = value.trim_end_matches(' ');
            if !value.is_empty() {
                values.insert(column.field, value.to_string());
            } else if column.needed {
                return Err(format!("{} is blank", column.field.name()));
            }
        }
        Ok(values)
    }

    /// Reads one line; `empty` has its identifier and its position.
    fn read_line(&self, text: &str, empty: &Line) -> Result<Line, String> {
        if text.trim_matches(' ').is_empty() {
            return Err("the line is blank".into());
        }
        let mut values = self.values_of(text)?;
        let mut kind = LineKind::Asset;
        for word in &self.words {
            // The word is not a value, so it is taken out.
            if values.get(&word.field) != Some(&word.word) {
                continue;
            }
            if kind != LineKind::Asset {
                return Err("two words say what kind of line it is".into());
            }
            kind = word.kind;
            values.remove(&word.field);
        }
        let house_number = values.remove(&Field::HouseNumber);
        self.check_house_number(house_number.as_deref(), kind)?;
        let start = seconds_in(&values, Field::ScheduledStart)?;
        let scheduled_start = start.map(|seconds| ClockTime::from_seconds(seconds).ok_or("scheduled_start is 48 hours or more")).transpose()?;
        Ok(Line {
            kind,
            scheduled_start,
            scheduled_length_seconds: seconds_in(&values, Field::ScheduledLength)?,
            house_number,
            title: values.remove(&Field::Title),
            artist: values.remove(&Field::Artist),
            return_identifier: values.remove(&Field::ReturnIdentifier),
            event_identifier: values.remove(&Field::EventIdentifier),
            advertising_identifier: values.remove(&Field::AdvertisingIdentifier),
            recording_code: values.remove(&Field::RecordingCode),
            ..empty.clone()
        })
    }

    fn check_house_number(&self, house_number: Option<&str>, kind: LineKind) -> Result<(), String> {
        match (house_number, self.most_house_number_digits) {
            (None, _) if kind == LineKind::Asset => Err("house_number is blank, and no word says that the line is something else".into()),
            (Some(number), Some(most)) if number.len() > most || !number.bytes().all(|digit| digit.is_ascii_digit()) => {
                Err(format!("house_number is {number:?}, not a number of at most {most} digits"))
            }
            _ => Ok(()),
        }
    }
}
