// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The contract of a data type. Each EBUCore data type is one file in `types/` with one structure that implements
//! `Entry`; the catalogue does the rest: the edits, the sources, the search, the XML (Extensible Markup Language) document
//! and the write-back.

use crate::error::{refused, Error, Result};
use crate::fields::{self, Field};
use crate::shared::LanguageText;
use crate::xml::{is_ebucore, Element};
use roxmltree::Node;
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// How dangerous a wrong edit is (the three permission tiers of WardBeckSystems/WBSps.ca-Site-building-tools#161), the
/// lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Titles, descriptions, tags: everybody may edit them.
    Descriptive,
    /// Read from the file and never typed by hand: a wrong value can break the sync or the playback.
    Technical,
    /// Rights and approvals: a wrong value has a legal or a financial cost.
    Rights,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::Descriptive, Tier::Technical, Tier::Rights];

    pub fn name(self) -> &'static str {
        match self {
            Tier::Technical => "technical",
            Tier::Descriptive => "descriptive",
            Tier::Rights => "rights",
        }
    }
}

/// The place of one entry in the database, for `Entry::save` and `Entry::load`. shared.rs adds the helpers for text with
/// its language, terms and dates.
pub struct EntryRow<'connection> {
    pub connection: &'connection Connection,
    pub entry: i64,
}

/// What a WAVE file says in its headers, for `Entry::from_file`. Its audio is not read.
pub struct FileFacts<'file> {
    /// The UUID (Universally Unique Identifier) of the asset.
    pub asset: &'file str,
    /// The content of the chunk `fmt `. Empty: the file has none.
    pub format: &'file [u8],
    /// The content of the chunk `bext`. Empty: the file has none.
    pub broadcast: &'file [u8],
    /// The bytes of audio. None: the chunks are wrong or not finished, so the header does not say it.
    pub audio_length: Option<u64>,
    /// The bytes of the whole file. None: a write-back can change them, because the file is an export.
    pub file_length: Option<u64>,
    /// The moment at which the recorder started the take, on its own clock with its zone, as SPROCKETS writes it in the
    /// iXML chunk (`WARD_BECK` / `CAPTURE_START`): `2026-12-30T20:15:00-05:00`. None: the file does not say it.
    pub capture_start: Option<&'file str>,
}

/// One value of one data type: one title, one identifier.
///
/// Its JSON (JavaScript Object Notation) form is what the API (Application Programming Interface) reads and gives. Put
/// `#[serde(deny_unknown_fields)]` on the structure, so that a wrong name is told and not lost.
pub trait Entry: Serialize + DeserializeOwned {
    /// The name in the API, in the migrations and in the export profiles: `titles`.
    const NAME: &'static str;
    /// The lowest tier of its fields.
    const TIER: Tier;
    /// Every field of the structure and of all that is inside it, with its tier. fields.rs has the shared shapes.
    const FIELDS: &'static [Field];
    /// The child elements of `coreMetadata` that this type reads and writes.
    const ELEMENTS: &'static [&'static str];
    /// Its migrations, in order: `&[include_str!("../../migrations/titles/1.sql")]`.
    const MIGRATIONS: &'static [&'static str];
    /// True: only a person may set the value, at a page or by importing a document. No measurement and no other part of the
    /// Tap may add, change or remove one.
    const BY_PERSON_ONLY: bool = false;

    /// Some: an asset can have the values from what it was made from (#162), and these are their kinds, the values of the field
    /// `kind`. An empty list: they have no kinds. None: they are about their own file or asset, and are never inherited.
    const INHERITED: Option<&'static [&'static str]> = None;

    /// Checks the value before it is kept.
    fn check(&self) -> std::result::Result<(), String>;
    /// Writes the row of this type. Why there is no "update": a change removes the entry and saves it again.
    fn save(&self, row: &EntryRow) -> rusqlite::Result<()>;
    fn load(row: &EntryRow) -> rusqlite::Result<Self>;
    /// The texts by which a person finds this value.
    fn search_lines(&self) -> Vec<LanguageText>;
    fn to_xml(&self) -> Element;
    /// Reads one element of `ELEMENTS`. What it has and this type cannot keep goes to `not_read`, so that no loss is silent.
    fn from_xml(node: Node, not_read: &mut Vec<String>) -> std::result::Result<Self, String>;

    /// False: the value stays in the catalogue and goes into no file. Why: personal data leaves only when it is declared.
    fn may_leave(&self) -> bool {
        true
    }
    /// Checks the value beside what the catalogue has: the other values of this asset and of other assets. It runs just
    /// before the value is kept, in the same transaction.
    fn check_beside(&self, _connection: &Connection, _asset: &str) -> Result<()> {
        Ok(())
    }
    /// Values that an asset has because its file names the asset `source` as what it was made from. They are kept when the
    /// file is first registered, and a person can change or remove them afterwards.
    fn from_source(_source: &str) -> Vec<Self> {
        Vec::new()
    }
    /// Values that every asset has without anybody entering them. They are shown and exported, and not kept.
    fn always(_asset: &str) -> Vec<Self> {
        Vec::new()
    }
    /// Gives what the file itself says of this type. It is kept when the file is registered, with the source `file`, in the
    /// place of what the file said before. None: nothing.
    fn from_file(_facts: &FileFacts) -> Option<Self> {
        None
    }
    /// Puts the element into `coreMetadata`. A type inside a shared parent does
    /// `core.child_named("ebucore:format").push(element)`.
    fn place(core: &mut Element, element: Element) {
        core.push(element);
    }
    /// Gives the elements of this type in `coreMetadata`. A type inside a shared parent looks there.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        core.children().filter(|child| Self::ELEMENTS.iter().any(|name| is_ebucore(*child, name) || is_dublin_core(*child, name))).collect()
    }
}

/// Tells whether `node` is the Dublin Core element `name`. Why: EBUCore takes `dc:source` as it is.
fn is_dublin_core(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name && node.tag_name().namespace() == Some("http://purl.org/dc/elements/1.1/")
}

/// A data type without its Rust type: what the registration line in types/mod.rs makes of each `Entry`.
pub struct DataType {
    pub name: &'static str,
    pub tier: Tier,
    pub fields: &'static [Field],
    pub elements: &'static [&'static str],
    pub migrations: &'static [&'static str],
    pub by_person_only: bool,
    pub inherited: Option<&'static [&'static str]>,
    /// Checks a value and gives it in its full form.
    pub(crate) check: fn(&Value) -> Result<Value>,
    pub(crate) save: fn(&EntryRow, &Value) -> Result<()>,
    pub(crate) load: fn(&EntryRow) -> Result<Value>,
    pub(crate) may_leave: fn(&Value) -> bool,
    pub(crate) check_beside: fn(&Value, &Connection, &str) -> Result<()>,
    pub(crate) from_source: fn(&str) -> Vec<Value>,
    pub(crate) always: fn(&str) -> Vec<Value>,
    /// Gives what a file says of this type, when it is a value that can be kept.
    pub(crate) from_file: fn(&FileFacts) -> Option<Value>,
    /// Puts a value into `coreMetadata`.
    pub(crate) write_xml: fn(&Value, &mut Element) -> Result<()>,
    /// Reads all the values of this type: each one, or why it cannot be kept.
    pub(crate) read_xml: fn(Node, &mut Vec<String>) -> Vec<Result<Value>>,
    /// Reads a value from the deserializer of tests/every_field.rs, which finds every field of the structure.
    #[cfg(test)]
    pub(crate) trace: fn(crate::tests::every_field::Tracer) -> std::result::Result<(), serde::de::value::Error>,
}

impl DataType {
    /// Gives the path and the tier of every field: `("position.timecode.value", Tier::Technical)`.
    pub fn every_field(&self) -> Vec<(String, Tier)> {
        fields::list(self.fields, self.tier)
    }

    pub const fn of<Kind: Entry>() -> DataType {
        DataType {
            name: Kind::NAME,
            tier: Kind::TIER,
            fields: Kind::FIELDS,
            elements: Kind::ELEMENTS,
            migrations: Kind::MIGRATIONS,
            by_person_only: Kind::BY_PERSON_ONLY,
            inherited: Kind::INHERITED,
            check: |value| {
                let entry = read::<Kind>(value)?;
                entry.check().map_err(|reason| Error::Refused(format!("{}: {reason}", Kind::NAME)))?;
                Ok(json!(entry))
            },
            save: |row, value| {
                let entry = read::<Kind>(value)?;
                entry.save(row)?;
                for line in entry.search_lines() {
                    row.connection.execute("INSERT INTO search_line (entry_id, language, content) VALUES (?1, ?2, ?3)", (row.entry, line.language, line.text))?;
                }
                Ok(())
            },
            load: |row| Ok(json!(Kind::load(row)?)),
            may_leave: |value| read::<Kind>(value).is_ok_and(|entry| entry.may_leave()),
            check_beside: |value, connection, asset| read::<Kind>(value)?.check_beside(connection, asset),
            from_source: |source| Kind::from_source(source).iter().map(|entry| json!(entry)).collect(),
            always: |asset| Kind::always(asset).iter().map(|entry| json!(entry)).collect(),
            from_file: |facts| Kind::from_file(facts).filter(|entry| entry.check().is_ok()).map(|entry| json!(entry)),
            write_xml: |value, core| {
                Kind::place(core, read::<Kind>(value)?.to_xml());
                Ok(())
            },
            read_xml: |core, not_read| {
                let read_one = |node| match Kind::from_xml(node, not_read) {
                    Ok(entry) => entry.check().map(|()| json!(entry)).or_else(|reason| refused(format!("{}: {reason}", Kind::NAME))),
                    Err(reason) => refused(format!("{}: {reason}", Kind::NAME)),
                };
                Kind::find(core).into_iter().map(read_one).collect()
            },
            #[cfg(test)]
            trace: |tracer| Kind::deserialize(tracer).map(drop),
        }
    }
}

/// Reads the JSON form of a value.
fn read<Kind: Entry>(value: &Value) -> Result<Kind> {
    Kind::deserialize(value).map_err(|error| Error::Refused(format!("{}: {error}", Kind::NAME)))
}
