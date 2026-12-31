// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Relations: the EBUCore elements `relation`, `isDerivedFrom`, `isVersionOf`, `hasPart` and the others of the same shape
//! (EBU (European Broadcasting Union) Tech 3293 §3.5, WardBeckSystems/WBSps.ca-Site-building-tools#183).
//!
//! They are the edges of the lineage graph. An asset can have many parents and many children. Each edge is kept once, with
//! the asset that declares it, and goes into the document of that asset. lineage.rs reads it from both ends.
//!
//! Not here: `hasTrackPart` and `isTrackPartOf`, which need two time ranges and a title, and `hasManifestation`, which has
//! another shape. An import tells them as not read.

use crate::entry::{Entry, EntryRow, Tier};
use crate::error::{refused, Error, Result};
use crate::fields::{descriptive, Field, TERM};
use crate::lineage;
use crate::shared::{check_link, check_optional, check_text, LanguageText, Term};
use crate::store::uuid_of;
use crate::types::identifiers::UUID_TERM;
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Where the target of a relation is, seen from the asset that has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// The target was first: the source, the whole, the older one.
    Above,
    /// The target came from this asset, or is a part of it.
    Below,
    /// The relation is the same from both ends.
    Beside,
}

impl Side {
    /// Gives the side from the other end.
    pub fn opposite(self) -> Side {
        match self {
            Side::Above => Side::Below,
            Side::Below => Side::Above,
            Side::Beside => Side::Beside,
        }
    }
}

/// The relations in which nothing can come before itself. A loop is looked for inside one family. Why not over all: a stem
/// is a part of the mix that is derived from it, and that is no loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Lineage,
    Whole,
    Replacement,
    Sequence,
}

/// What the name of a relation says. Two names with the same `pair` are the two ends of one edge, or say the same.
#[derive(Debug)]
pub struct Meaning {
    pub name: &'static str,
    pub pair: &'static str,
    pub side: Side,
    /// None: the relation can loop.
    pub family: Option<Family>,
}

const fn meaning(name: &'static str, pair: &'static str, side: Side, family: Option<Family>) -> Meaning {
    Meaning { name, pair, side, family }
}

/// Every name, in the order of the schema. The sides follow the text of the schema.
const MEANINGS: [Meaning; 31] = [
    meaning("relation", "relation", Side::Beside, None),
    meaning("isRelatedTo", "related", Side::Beside, None),
    // The schema: "another following resource in an ordered sequence".
    meaning("isNextInSequence", "sequence", Side::Below, Some(Family::Sequence)),
    meaning("followsInSequence", "sequence", Side::Above, Some(Family::Sequence)),
    meaning("isVersionOf", "version", Side::Above, Some(Family::Lineage)),
    meaning("hasVersion", "version", Side::Below, Some(Family::Lineage)),
    meaning("isReplacedBy", "replacement", Side::Below, Some(Family::Replacement)),
    meaning("replaces", "replacement", Side::Above, Some(Family::Replacement)),
    meaning("isRequiredBy", "requirement", Side::Below, None),
    meaning("requires", "requirement", Side::Above, None),
    meaning("isPartOf", "part", Side::Above, Some(Family::Whole)),
    meaning("hasPart", "part", Side::Below, Some(Family::Whole)),
    meaning("references", "reference", Side::Above, None),
    meaning("isFormatOf", "format", Side::Above, None),
    meaning("hasFormat", "format", Side::Below, None),
    meaning("isEpisodeOf", "episode", Side::Above, Some(Family::Whole)),
    meaning("isSeasonOf", "season", Side::Above, Some(Family::Whole)),
    meaning("hasEpisode", "episode", Side::Below, Some(Family::Whole)),
    meaning("hasSeason", "season", Side::Below, Some(Family::Whole)),
    meaning("hasSeries", "series", Side::Below, Some(Family::Whole)),
    meaning("isSeriesOf", "series", Side::Above, Some(Family::Whole)),
    meaning("isMemberOf", "member", Side::Above, Some(Family::Whole)),
    meaning("hasMember", "member", Side::Below, Some(Family::Whole)),
    meaning("sameAs", "same", Side::Beside, None),
    meaning("hasParent", "parent", Side::Above, Some(Family::Lineage)),
    meaning("isParentOf", "parent", Side::Below, Some(Family::Lineage)),
    meaning("hasChild", "parent", Side::Below, Some(Family::Lineage)),
    meaning("isChildOf", "parent", Side::Above, Some(Family::Lineage)),
    meaning("hasMaster", "master", Side::Above, Some(Family::Lineage)),
    meaning("isMasterOf", "master", Side::Below, Some(Family::Lineage)),
    meaning("isDerivedFrom", "derivation", Side::Above, Some(Family::Lineage)),
];

/// The names alone, for `Entry::ELEMENTS`.
const NAMES: [&str; MEANINGS.len()] = {
    let mut names = [""; MEANINGS.len()];
    let mut position = 0;
    while position < names.len() {
        names[position] = MEANINGS[position].name;
        position += 1;
    }
    names
};

/// Gives what the name of an element says. None: it is not a relation of this type.
pub fn meaning_of(name: &str) -> Option<&'static Meaning> {
    MEANINGS.iter().find(|meaning| meaning.name == name)
}

/// The UUID (Universally Unique Identifier) of an asset, or of another thing with one, in its one written form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AssetUuid(String);

impl TryFrom<String> for AssetUuid {
    type Error = Error;
    fn try_from(text: String) -> Result<AssetUuid> {
        uuid_of(&text).map(AssetUuid)
    }
}

impl From<AssetUuid> for String {
    fn from(uuid: AssetUuid) -> String {
        uuid.0
    }
}

impl AssetUuid {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reads `urn:uuid:…`. None: the text is something else.
    pub fn from_urn(text: &str) -> Option<AssetUuid> {
        text.to_ascii_lowercase().starts_with("urn:uuid:").then(|| AssetUuid::try_from(text.to_string()).ok()).flatten()
    }

    /// Gives an element of the EBUCore type identifierType, as every asset has for its own UUID.
    pub fn to_xml(&self, name: &str) -> Element {
        let element = Element::new(name).attribute("typeLabel", Some("UUID")).attribute("typeLink", Some(UUID_TERM));
        element.child(Element::new("dc:identifier").text(&format!("urn:uuid:{}", self.0)))
    }
}

/// The other end of a relation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// An asset, by its UUID. Only these are edges of the graph.
    Asset(AssetUuid),
    /// Something with another identifier, such as a house number.
    Identifier {
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<Term>,
    },
    Link(String),
    Text(String),
}

/// One relation of the asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    /// The name of the EBUCore element: `isDerivedFrom`.
    pub relation: String,
    pub target: Target,
    /// What kind of relation it is, above all for the element `relation`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub relation_type: Option<Term>,
    /// The place of the asset in an ordered group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_order_number: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_number_of_group_members: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordered_group: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Reads an attribute that is a number or a truth value.
fn parsed<Value: std::str::FromStr>(node: Node, name: &str) -> std::result::Result<Option<Value>, String> {
    attribute_of(node, name).map(|text| text.parse().map_err(|_| format!("{name} {text:?} is not in the right form"))).transpose()
}

/// Reads the target. The same UUID can be in any of the three forms.
fn read_target(node: Node, not_read: &mut Vec<String>) -> Option<Target> {
    if let Some(identifier) = children_named(node, "relationIdentifier").next() {
        let value = children_named(identifier, "identifier").next().and_then(text_of)?;
        tell_others(identifier, "relationIdentifier", &["type*", "identifier"], not_read);
        return Some(AssetUuid::from_urn(&value).map_or_else(|| Target::Identifier { value, scheme: Term::from_xml(identifier, "type") }, Target::Asset));
    }
    if let Some(link) = children_named(node, "relationLink").next().and_then(text_of) {
        return Some(AssetUuid::from_urn(&link).map_or(Target::Link(link), Target::Asset));
    }
    let text = children_named(node, "relation").next().and_then(text_of)?;
    Some(AssetUuid::from_urn(&text).map_or(Target::Text(text), Target::Asset))
}

/// Every form of `Target`.
const TARGET: &[Field] = &[descriptive("asset"), descriptive("identifier").with(&[descriptive("value"), descriptive("scheme").with(TERM)]), descriptive("link"), descriptive("text")];

impl Entry for Relation {
    const NAME: &'static str = "relations";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("relation"), descriptive("target").with(TARGET), descriptive("type").with(TERM),
        descriptive("running_order_number"), descriptive("total_number_of_group_members"), descriptive("ordered_group"),
        descriptive("note"),
    ];
    const ELEMENTS: &'static [&'static str] = &NAMES;
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/relations/1.sql")];

    fn check(&self) -> std::result::Result<(), String> {
        if meaning_of(&self.relation).is_none() {
            return Err(format!("relation is one of {}", NAMES.join(", ")));
        }
        match &self.target {
            Target::Asset(_) => {}
            Target::Identifier { value, scheme } => {
                check_text("the identifier of the target", value)?;
                Term::check("the scheme of the target", scheme)?;
            }
            Target::Link(link) => check_link("the link of the target", &Some(link.clone()))?,
            Target::Text(text) => check_text("the target", text)?,
        }
        if self.running_order_number.is_some_and(|number| number < 0) || self.total_number_of_group_members.is_some_and(|number| number < 1) {
            return Err("a running order number is 0 or more, and a group has 1 member or more".into());
        }
        Term::check("the type", &self.relation_type)?;
        check_optional("the note", &self.note)
    }

    /// Refuses an edge that is there already, from either end, and one that would close a loop.
    fn check_beside(&self, connection: &Connection, asset: &str) -> Result<()> {
        let (Target::Asset(target), Some(meaning)) = (&self.target, meaning_of(&self.relation)) else { return Ok(()) };
        let target = target.as_str();
        if target == asset {
            return refused("relations: an asset has no relation to itself");
        }
        // Not for `relation`: only its type and its note say what it is, so two of them can both be true.
        let same = |edge: &lineage::Edge| edge.other == target && edge.meaning.pair == meaning.pair && edge.side() == meaning.side && meaning.name != "relation";
        if let Some(edge) = lineage::edges(connection, asset)?.into_iter().find(same) {
            let keeper = if edge.own { asset } else { target };
            return refused(format!("relations: the two assets have this relation already: {} in {keeper}", edge.meaning.name));
        }
        let Some(family) = meaning.family else { return Ok(()) };
        if lineage::reach(connection, asset, family, meaning.side.opposite(), usize::MAX)?.iter().any(|step| step.uuid == target) {
            return refused(format!("relations: {} {target} would close a loop", self.relation));
        }
        Ok(())
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let (mut asset, mut identifier, mut link, mut text, mut scheme) = (None, None, None, None, &None);
        match &self.target {
            Target::Asset(uuid) => asset = Some(uuid.as_str()),
            Target::Identifier { value, scheme: of_value } => (identifier, scheme) = (Some(value), of_value),
            Target::Link(target) => link = Some(target),
            Target::Text(target) => text = Some(target),
        }
        let sql = "INSERT INTO relation VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        row.connection.execute(sql, (row.entry, &self.relation, asset, identifier, link, text, self.running_order_number, self.total_number_of_group_members, self.ordered_group, &self.note))?;
        row.save_term("type", &self.relation_type)?;
        row.save_term("scheme", scheme)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Relation> {
        let (relation_type, scheme) = (row.load_term("type")?, row.load_term("scheme")?);
        let sql = "SELECT name, target_uuid, target_identifier, target_link, target_text, running_order_number, group_size, ordered_group, note FROM relation WHERE entry_id = ?1";
        row.connection.query_row(sql, [row.entry], |columns| {
            let target = if let Some(uuid) = columns.get(1)? {
                Target::Asset(AssetUuid(uuid))
            } else if let Some(value) = columns.get(2)? {
                Target::Identifier { value, scheme }
            } else if let Some(link) = columns.get(3)? {
                Target::Link(link)
            } else {
                Target::Text(columns.get(4)?)
            };
            Ok(Relation { relation: columns.get(0)?, target, relation_type, running_order_number: columns.get(5)?, total_number_of_group_members: columns.get(6)?, ordered_group: columns.get(7)?, note: columns.get(8)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let target = match &self.target {
            Target::Asset(AssetUuid(text)) | Target::Identifier { value: text, .. } | Target::Link(text) | Target::Text(text) => text,
        };
        let mut lines = vec![LanguageText::plain(target)];
        lines.extend(Term::search_line(&self.relation_type));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Term::to_xml(&self.relation_type, "type", Element::new(&format!("ebucore:{}", self.relation)))
            .attribute("runningOrderNumber", self.running_order_number)
            .attribute("totalNumberOfGroupMembers", self.total_number_of_group_members)
            .attribute("orderedGroupFlag", self.ordered_group)
            .attribute("note", self.note.as_ref());
        element.child(match &self.target {
            Target::Asset(uuid) => uuid.to_xml("ebucore:relationIdentifier"),
            Target::Identifier { value, scheme } => Term::to_xml(scheme, "type", Element::new("ebucore:relationIdentifier")).child(Element::new("dc:identifier").text(value)),
            Target::Link(link) => Element::new("ebucore:relationLink").text(link),
            Target::Text(text) => Element::new("dc:relation").text(text),
        })
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> std::result::Result<Relation, String> {
        let relation = node.tag_name().name().to_string();
        tell_others(node, &relation, &["type*", "relation", "relationIdentifier", "relationLink", "runningOrderNumber", "totalNumberOfGroupMembers", "orderedGroupFlag", "note"], not_read);
        // The schema has the truth values 1 and 0 too.
        let ordered_group = match attribute_of(node, "orderedGroupFlag").as_deref() {
            None => None,
            Some("true" | "1") => Some(true),
            Some("false" | "0") => Some(false),
            Some(other) => return Err(format!("orderedGroupFlag {other:?} is not in the right form")),
        };
        Ok(Relation {
            target: read_target(node, not_read).ok_or_else(|| format!("{relation} has no target"))?,
            relation_type: Term::from_xml(node, "type"),
            running_order_number: parsed(node, "runningOrderNumber")?,
            total_number_of_group_members: parsed(node, "totalNumberOfGroupMembers")?,
            ordered_group,
            note: attribute_of(node, "note"),
            relation,
        })
    }

    /// The recipe of an export or a repair names one source (WardBeckSystems/WBSps.ca-Site-building-tools#138).
    fn from_source(source: &str) -> Vec<Relation> {
        let target = Target::Asset(AssetUuid(source.into()));
        vec![Relation { relation: "isDerivedFrom".into(), target, relation_type: None, running_order_number: None, total_number_of_group_members: None, ordered_group: None, note: None }]
    }
}

#[cfg(test)]
#[path = "relations_tests.rs"]
mod tests;
