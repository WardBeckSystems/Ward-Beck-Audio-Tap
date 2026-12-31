// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Parts: the EBUCore element `part` (EBU (European Broadcasting Union) Tech 3293 §3.4,
//! WardBeckSystems/WBSps.ca-Site-building-tools#191).
//!
//! A part is a range of the timeline with a name or a type: a chapter, a scene, a virtual clip. A marker is a part with no
//! duration. A part that is a virtual clip (#160) names it by its UUID (Universally Unique Identifier) and says nothing
//! more of it.
//!
//! EBUCore lets a part have all that an asset has. Only its titles and the UUID of its clip are kept; an import tells the rest.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, POSITION, TERM, TEXT};
use crate::shared::{check_optional, LanguageText, Term};
use crate::timeline::{self, duration_of, Position, Time};
use crate::types::relations::AssetUuid;
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// One part of the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// The start, and the duration when it is a range.
    pub position: Position,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    /// What kind of part it is: `chapter`, `marker`, `virtual clip`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub part_type: Option<Term>,
    /// The name with its language, when it has more than one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub titles: Vec<LanguageText>,
    /// The virtual clip that this part is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<AssetUuid>,
    /// EBUCore partId: letters, digits and `.-_:`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<i64>,
    /// How many parts of this type there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_number: Option<i64>,
}

/// Reads an attribute that is a whole number.
fn number(node: Node, name: &str) -> Result<Option<i64>, String> {
    attribute_of(node, name).map(|text| text.parse().map_err(|_| format!("{name} {text:?} is not a whole number"))).transpose()
}

impl Entry for Part {
    const NAME: &'static str = "parts";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("position").with(POSITION), descriptive("name"), descriptive("definition"), descriptive("type").with(TERM),
        descriptive("titles").with(TEXT), descriptive("clip"), descriptive("identifier"), descriptive("number"),
        descriptive("total_number"),
    ];
    const ELEMENTS: &'static [&'static str] = &["part"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/parts/1.sql")];

    fn check(&self) -> Result<(), String> {
        self.position.check()?;
        if self.name.is_none() && self.part_type.is_none() && self.titles.is_empty() && self.clip.is_none() {
            return Err("a part needs a name, a title, a type or a clip".into());
        }
        if self.clip.is_some() && self.position.duration_samples.is_none() {
            return Err("a part that is a clip needs its duration".into());
        }
        check_optional("the name", &self.name)?;
        check_optional("the definition", &self.definition)?;
        Term::check("the type", &self.part_type)?;
        if !self.titles.is_empty() {
            LanguageText::check_list("a title", &self.titles)?;
        }
        match &self.identifier {
            Some(identifier) if identifier.is_empty() || !identifier.chars().all(|character| character.is_alphanumeric() || ".-_:".contains(character)) => Err(format!("the identifier {identifier:?} has more than letters, digits and .-_:")),
            _ => Ok(()),
        }
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let sql = "INSERT INTO part (entry_id, identifier, name, definition, number, total_number, clip_uuid) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        row.connection.execute(sql, (row.entry, &self.identifier, &self.name, &self.definition, self.number, self.total_number, self.clip.as_ref().map(AssetUuid::as_str)))?;
        Position::save(&Some(self.position.clone()), row, "part")?;
        row.save_texts("title", &self.titles)?;
        row.save_term("type", &self.part_type)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Part> {
        let (part_type, titles) = (row.load_term("type")?, row.load_texts("title")?);
        // A part is never kept without a position.
        let position = Position::load(row, "part")?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        row.connection.query_row("SELECT identifier, name, definition, number, total_number, clip_uuid FROM part WHERE entry_id = ?1", [row.entry], |columns| {
            let clip = columns.get::<_, Option<String>>(5)?.and_then(|uuid| AssetUuid::try_from(uuid).ok());
            Ok(Part { position, name: columns.get(1)?, definition: columns.get(2)?, part_type, titles, clip, identifier: columns.get(0)?, number: columns.get(3)?, total_number: columns.get(4)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = self.titles.clone();
        lines.extend([&self.name, &self.definition, &self.identifier].into_iter().flatten().map(|text| LanguageText::plain(text)));
        lines.extend(self.clip.as_ref().map(|clip| LanguageText::plain(clip.as_str())));
        lines.extend(Term::search_line(&self.part_type));
        lines
    }

    fn to_xml(&self) -> Element {
        let mut element = Term::to_xml(&self.part_type, "type", Element::new("ebucore:part"))
            .attribute("partId", self.identifier.as_ref())
            .attribute("partName", self.name.as_ref())
            .attribute("partDefinition", self.definition.as_ref())
            .attribute("partNumber", self.number)
            .attribute("partTotalNumber", self.total_number);
        if !self.titles.is_empty() {
            element.push(self.titles.iter().fold(Element::new("ebucore:title"), |title, text| title.child(text.to_xml("dc:title"))));
        }
        if let Some(clip) = &self.clip {
            element.push(clip.to_xml("ebucore:identifier"));
        }
        self.position.hold_timecode(self.position.add_range(element))
    }

    /// Gives the parts, and not the holders around another element.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        timeline::find(core, &["part"])
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Part, String> {
        let name = attribute_of(node, "partName");
        tell_others(node, "part", &["type*", "title", "identifier", "partStartTime", "partDuration", "partEndTime", "partId", "partName", "partDefinition", "partNumber", "partTotalNumber"], not_read);
        let start = children_named(node, "partStartTime").next().ok_or("a part has no start, and only parts of the timeline are kept")?;
        let time = Time::read(start)?;
        let position = Position::read(node, Some(start), duration_of(node, &time)?, not_read)?.ok_or("a part with no position")?;
        let mut identifiers = children_named(node, "identifier").filter_map(text_of);
        let clip = identifiers.next().and_then(|text| {
            let clip = AssetUuid::from_urn(&text);
            if clip.is_none() {
                not_read.push("part: not kept: an identifier that is no UUID".into());
            }
            clip
        });
        not_read.extend(identifiers.map(|_| "part: not kept: a second identifier".to_string()));
        Ok(Part {
            position,
            name,
            definition: attribute_of(node, "partDefinition"),
            part_type: Term::from_xml(node, "type"),
            titles: children_named(node, "title").flat_map(|title| children_named(title, "title")).filter_map(LanguageText::from_xml).collect(),
            clip,
            identifier: attribute_of(node, "partId"),
            number: number(node, "partNumber")?,
            total_number: number(node, "partTotalNumber")?,
        })
    }
}

#[cfg(test)]
#[path = "parts_tests.rs"]
mod tests;
