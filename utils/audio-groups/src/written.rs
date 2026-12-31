// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The written form of a record, JSON (JavaScript Object Notation), and why one is refused.
//!
//! **Versions.** `schema` is a name and a number, `name/1`. The number goes up only when an older program would use
//! the new record wrongly; such a program refuses it. What an older program can ignore is a new field with no new
//! number: it is kept, and written again after the known fields, by name.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fmt::{Display, Formatter, Result as Written};

/// The most characters of a reason. Why: a reason can repeat a part of the text that it refuses.
const MOST_REASON: usize = 300;

/// The name and the newest version of a written form, and its longest text in bytes.
pub(crate) struct Form {
    pub name: &'static str,
    pub version: u32,
    pub most_text: usize,
}

/// Why a record is refused.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// The text is not such a record.
    NotARecord(String),
    /// A newer version wrote the record. It is not read, because a part of it that matters could be lost.
    NewerRecord { version: u32, known: u32 },
    /// A limit of this crate, with what it is.
    TooMany(String),
    /// A value that is wrong, with its place.
    NotValid(String),
}

fn short(reason: &dyn Display) -> String {
    reason.to_string().chars().take(MOST_REASON).collect()
}

impl Refusal {
    pub(crate) fn not_a_record(reason: impl Display) -> Refusal {
        Refusal::NotARecord(short(&reason))
    }

    pub(crate) fn not_valid(reason: impl Display) -> Refusal {
        Refusal::NotValid(short(&reason))
    }
}

impl Display for Refusal {
    fn fmt(&self, text: &mut Formatter) -> Written {
        match self {
            Refusal::NotARecord(why) => write!(text, "not a record of this kind: {why}"),
            Refusal::NewerRecord { version, known } => write!(text, "the record has version {version} and this program knows up to {known}; use a newer program"),
            Refusal::TooMany(limit) => write!(text, "over a limit: {limit}"),
            Refusal::NotValid(why) => write!(text, "not valid: {why}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Reads only the version, so that a newer record gives that reason and not a strange one.
#[derive(Deserialize)]
struct Head {
    schema: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Whole<Record> {
    schema: String,
    #[serde(flatten)]
    record: Record,
}

impl Form {
    pub(crate) fn read<Record: DeserializeOwned>(&self, text: &str) -> Result<Record, Refusal> {
        self.check_length(text)?;
        let head: Head = serde_json::from_str(text).map_err(Refusal::not_a_record)?;
        let schema = head.schema.ok_or_else(|| Refusal::not_a_record("it has no schema"))?;
        let version = schema.strip_prefix(self.name).and_then(|rest| rest.strip_prefix('/'));
        let version = version.filter(|version| version.bytes().all(|digit| digit.is_ascii_digit())).and_then(|version| version.parse::<u32>().ok());
        match version {
            Some(newer) if newer > self.version => return Err(Refusal::NewerRecord { version: newer, known: self.version }),
            Some(known) if known > 0 => {}
            _ => return Err(Refusal::not_a_record(format!("its schema is {schema:?}"))),
        }
        let whole: Whole<Record> = serde_json::from_str(text).map_err(Refusal::not_a_record)?;
        Ok(whole.record)
    }

    /// Gives the written form of a record that was checked. What cannot be read again as the same record is refused.
    pub(crate) fn write<Record: Serialize + DeserializeOwned + PartialEq>(&self, record: &Record) -> Result<String, Refusal> {
        let whole = Whole { schema: format!("{}/{}", self.name, self.version), record };
        let mut text = serde_json::to_string_pretty(&whole).map_err(Refusal::not_a_record)?;
        text.push('\n');
        self.check_length(&text)?;
        if self.read::<Record>(&text).ok().as_ref() != Some(record) {
            return Err(Refusal::not_valid("an unknown field has the name of a known one"));
        }
        Ok(text)
    }

    fn check_length(&self, text: &str) -> Result<(), Refusal> {
        if text.len() > self.most_text {
            return Err(Refusal::TooMany(format!("a record has at most {} bytes", self.most_text)));
        }
        Ok(())
    }
}
