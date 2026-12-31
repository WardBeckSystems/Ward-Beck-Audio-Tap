// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Tempo and key (WardBeckSystems/WBSps.ca-Site-building-tools#151).
//!
//! ```json
//! {"tempo": 120.0, "key": {"tonic": "F#", "mode": "minor"}, "note": "the second half is faster"}
//! ```
//!
//! Two things, kept apart:
//!
//! - **What a person declares** is an entry of this type. No measurement can add, change or remove one (`BY_PERSON_ONLY`).
//! - **What the Tap heard in the file** is in the table `music_heard`, with a confidence or the reason why it is not known.
//!   It never becomes an entry. Where a person declared a tempo or a key, the search does not look at the one that was heard.
//!
//! EBUCore has no element for a tempo or a key, and the address of a namespace of our own is not decided (#194). So this
//! type stays in the catalogue: it goes into no document and no file.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field};
use crate::shared::{check_optional, LanguageText};
use crate::store::{role_of, uuid_of, Store, NOW};
use crate::wave::WaveFile;
use crate::xml::Element;
use crate::{Error, Result as CatalogueResult};
use roxmltree::Node;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;

/// The tempos that can be declared, in beats per minute.
const TEMPOS: std::ops::RangeInclusive<f64> = 10.0..=400.0;
/// The names of the twelve notes, as they are shown for a key that was heard: the more usual name of each.
const NOTES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Major,
    Minor,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Major => "major",
            Mode::Minor => "minor",
        }
    }

    fn of(name: &str) -> Mode {
        if name == "minor" { Mode::Minor } else { Mode::Major }
    }
}

/// A key: its first note, and major or minor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicalKey {
    /// `C`, `F#`, `Bb`.
    pub tonic: String,
    pub mode: Mode,
}

/// Gives the number of a note, 0 for C, and the text after it.
fn note_at_start(text: &str) -> Option<(usize, &str)> {
    let letter = text.chars().next()?.to_ascii_uppercase();
    let note = [('C', 0), ('D', 2), ('E', 4), ('F', 5), ('G', 7), ('A', 9), ('B', 11)].iter().find(|(name, _)| *name == letter)?.1;
    let rest = &text[1..];
    for (sign, change) in [("#", 1), ("♯", 1), ("b", 11), ("♭", 11)] {
        if let Some(rest) = rest.strip_prefix(sign) {
            return Some(((note + change) % 12, rest));
        }
    }
    Some((note, rest))
}

/// Gives the number of a note that is alone in `text`.
fn note_of(text: &str) -> Option<usize> {
    note_at_start(text).filter(|(_, rest)| rest.is_empty()).map(|(note, _)| note)
}

/// Reads a key that a person looks for: `F# minor`, `Gbm`, `C`, `Am`. With no mode it is both.
pub fn read_key(text: &str) -> Option<(usize, Option<Mode>)> {
    let (note, rest) = note_at_start(text.trim())?;
    let mode = match rest.trim() {
        "" => None,
        "m" | "min" => Some(Mode::Minor),
        "M" | "maj" => Some(Mode::Major),
        word if word.eq_ignore_ascii_case("minor") => Some(Mode::Minor),
        word if word.eq_ignore_ascii_case("major") => Some(Mode::Major),
        _ => return None,
    };
    Some((note, mode))
}

/// Gives the usual name of a key that was heard.
pub fn key_name(note: usize, mode: Mode) -> String {
    format!("{} {}", NOTES[note % 12], mode.name())
}

/// The tempo and the key that a person declares.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Music {
    /// In beats per minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<MusicalKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Entry for Music {
    const NAME: &'static str = "music";
    const TIER: Tier = Tier::Descriptive;
    /// EBUCore has none.
    const FIELDS: &'static [Field] = &[descriptive("tempo"), descriptive("key").with(&[descriptive("tonic"), descriptive("mode")]), descriptive("note")];
    const ELEMENTS: &'static [&'static str] = &[];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/music/1.sql")];
    const BY_PERSON_ONLY: bool = true;

    fn check(&self) -> Result<(), String> {
        if self.tempo.is_none() && self.key.is_none() {
            return Err("a tempo or a key is needed".into());
        }
        if self.tempo.is_some_and(|tempo| !TEMPOS.contains(&tempo)) {
            return Err(format!("the tempo is from {} to {} beats per minute", TEMPOS.start(), TEMPOS.end()));
        }
        if let Some(key) = self.key.as_ref().filter(|key| note_of(&key.tonic).is_none()) {
            return Err(format!("the tonic {:?} is not a note such as C, F# or Bb", key.tonic));
        }
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let key = self.key.as_ref();
        let note = key.and_then(|key| note_of(&key.tonic)).map(|note| note as i64);
        row.connection.execute("INSERT INTO music VALUES (?1, ?2, ?3, ?4, ?5, ?6)", (row.entry, self.tempo, key.map(|key| &key.tonic), note, key.map(|key| key.mode.name()), &self.note))?;
        Ok(())
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Music> {
        row.connection.query_row("SELECT tempo, tonic, mode, remark FROM music WHERE entry_id = ?1", [row.entry], |columns| {
            let mode: Option<String> = columns.get(2)?;
            let key = columns.get::<_, Option<String>>(1)?.zip(mode).map(|(tonic, mode)| MusicalKey { tonic, mode: Mode::of(&mode) });
            Ok(Music { tempo: columns.get(0)?, key, note: columns.get(3)? })
        })
    }

    /// Only the note: a tempo and a key have their own search, and "A minor" as words would find every "a".
    fn search_lines(&self) -> Vec<LanguageText> {
        self.note.as_deref().map(LanguageText::plain).into_iter().collect()
    }

    fn may_leave(&self) -> bool {
        false
    }

    fn to_xml(&self) -> Element {
        // Never written, because `may_leave` is false.
        Element::new("music")
    }

    fn find<'node, 'input>(_core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        Vec::new()
    }

    fn from_xml(_node: Node, _not_read: &mut Vec<String>) -> Result<Music, String> {
        Err("EBUCore has no tempo and no key".into())
    }
}

// ── what the Tap heard ───────────────────────────────────────────────────────────────────────────────────────────────

/// A tempo that was heard, with its confidence from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeardTempo {
    pub beats_per_minute: f64,
    pub confidence: f64,
}

/// A key that was heard, with its confidence from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeardKey {
    /// 0 is C.
    pub note: usize,
    pub mode: Mode,
    pub confidence: f64,
}

/// What was heard in the file of an asset. An error is the reason why it is not known.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardMusic {
    pub seconds: f64,
    /// False: the file goes on after that.
    pub is_whole: bool,
    pub tempo: Result<HeardTempo, String>,
    pub key: Result<HeardKey, String>,
}

impl Store {
    /// Keeps what was heard in the file of an asset, or why it could not be listened to, in the place of what was heard
    /// before. The values that a person declared, and the revision of the asset, stay as they are.
    pub fn keep_heard_music(&self, uuid: &str, version: u32, heard: &Result<HeardMusic, String>) -> CatalogueResult<()> {
        let uuid = uuid_of(uuid)?;
        let music = heard.as_ref().ok();
        let (tempo, key) = (music.map(|music| &music.tempo), music.map(|music| &music.key));
        let (tempo_value, key_value) = (tempo.and_then(|tempo| tempo.as_ref().ok()), key.and_then(|key| key.as_ref().ok()));
        let reason = |result: Option<Option<&String>>| result.flatten().cloned();
        self.write(|transaction| {
            role_of(transaction, &uuid)?;
            transaction.execute(
                &format!("INSERT OR REPLACE INTO music_heard VALUES (?1, ?2, {NOW}, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"),
                rusqlite::params![
                    uuid,
                    version,
                    music.map(|music| music.seconds),
                    music.map(|music| music.is_whole),
                    tempo_value.map(|tempo| tempo.beats_per_minute),
                    tempo_value.map(|tempo| tempo.confidence),
                    reason(tempo.map(|tempo| tempo.as_ref().err())),
                    key_value.map(|key| key.note as i64),
                    key_value.map(|key| key.mode.name()),
                    key_value.map(|key| key.confidence),
                    reason(key.map(|key| key.as_ref().err())),
                    heard.as_ref().err(),
                ],
            )?;
            Ok(())
        })
    }

    /// Gives what was heard in the file of an asset: `{version, heard_at, seconds, is_whole, tempo, key, failure}`. `tempo` is
    /// `{beats_per_minute, confidence}` or `{unknown: reason}`, `key` is `{name, tonic, mode, confidence}` or the same. Null:
    /// nobody has listened to it.
    pub fn heard_music(&self, uuid: &str) -> CatalogueResult<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            role_of(transaction, &uuid)?;
            let sql = "SELECT version, heard_at, seconds, is_whole, tempo, tempo_confidence, tempo_reason, note, mode, key_confidence, key_reason, failure FROM music_heard WHERE asset_uuid = ?1";
            let heard = transaction.query_row(sql, [&uuid], |row| {
                let unknown = |column: usize| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(column)?.map_or(Value::Null, |reason| json!({"unknown": reason})));
                let tempo = match row.get::<_, Option<f64>>(4)? {
                    Some(tempo) => json!({"beats_per_minute": tempo, "confidence": row.get::<_, Option<f64>>(5)?}),
                    None => unknown(6)?,
                };
                let key = match row.get::<_, Option<u32>>(7)?.map(|note| note as usize).zip(row.get::<_, Option<String>>(8)?) {
                    Some((note, mode)) => json!({"name": key_name(note, Mode::of(&mode)), "tonic": NOTES[note % 12], "mode": mode, "confidence": row.get::<_, Option<f64>>(9)?}),
                    None => unknown(10)?,
                };
                Ok(json!({"version": row.get::<_, u32>(0)?, "heard_at": row.get::<_, String>(1)?, "seconds": row.get::<_, Option<f64>>(2)?, "is_whole": row.get::<_, Option<bool>>(3)?, "tempo": tempo, "key": key, "failure": row.get::<_, Option<String>>(11)?}))
            });
            Ok(heard.optional()?.unwrap_or(Value::Null))
        })
    }

    /// Gives the assets that have a file and were not listened to by this version, the newest first: at most `limit`.
    pub fn not_heard(&self, version: u32, limit: u32) -> CatalogueResult<Vec<String>> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT uuid FROM asset WHERE EXISTS (SELECT 1 FROM asset_file WHERE asset_uuid = uuid)
               AND NOT EXISTS (SELECT 1 FROM music_heard WHERE asset_uuid = uuid AND version = ?1)
             ORDER BY registered_at DESC, uuid LIMIT ?2",
        )?;
        let rows = statement.query_map((version, limit), |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Gives the assets that have a file, the newest first: at most `limit`.
    pub fn with_file(&self, limit: u32) -> CatalogueResult<Vec<String>> {
        // No row has this version, so none is left out.
        self.not_heard(u32::MAX, limit)
    }

    /// Gives a file that is this asset now. A file with another UUID (Universally Unique Identifier), or with none, at a
    /// place where the asset was seen is not taken.
    pub fn file_of(&self, uuid: &str) -> CatalogueResult<PathBuf> {
        let uuid = uuid_of(uuid)?;
        let paths: Vec<String> = self.read(|transaction| {
            role_of(transaction, &uuid)?;
            let mut statement = transaction.prepare("SELECT path FROM asset_file WHERE asset_uuid = ?1 ORDER BY seen_at DESC, path")?;
            let paths = statement.query_map([&uuid], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(paths)
        })?;
        let is_the_asset = |path: &PathBuf| path.is_file() && WaveFile::read(path).is_ok_and(|file| file.uuid.as_ref() == Some(&uuid));
        paths.into_iter().map(PathBuf::from).find(is_the_asset).ok_or_else(|| Error::NotFound(format!("{uuid}: no file of this asset is at a place where it was seen")))
    }
}

#[cfg(test)]
#[path = "music_tests.rs"]
mod tests;
