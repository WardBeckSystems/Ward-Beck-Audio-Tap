// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Microphones and equipment: a part of the EBUCore element `artefact` (EBU (European Broadcasting Union) Tech 3293 §3.4.6
//! and §3.26, WardBeckSystems/WBSps.ca-Site-building-tools#193).
//!
//! The decision for that issue, for the owner to confirm: **only the microphones and the equipment that matter to the
//! audio**. Costumes, food, animals, the stage properties (`props`) and every other artefact are metadata of the picture
//! and out of scope. The attribute typeLabel of the element says which of the two kinds it is; an import leaves every other
//! artefact out and says so. Prices, owners, dates of purchase and the box on the picture are not kept.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY, POSITION, TERM, TEXT};
use crate::shared::{check_optional, LanguageText, Term};
use crate::timeline::{self, Position};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// What is in scope.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Microphone,
    Equipment,
}

impl Kind {
    /// The typeLabel in the document.
    fn label(self) -> &'static str {
        match self {
            Kind::Microphone => "microphone",
            Kind::Equipment => "audio equipment",
        }
    }
}

/// One microphone or one device that the asset was made with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Equipment {
    pub kind: Kind,
    /// What kind of microphone or device it is: `ribbon microphone`, `preamplifier`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub equipment_type: Option<Term>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<LanguageText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The number on this one: its serial number, or the number of the house.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub descriptions: Vec<LanguageText>,
    /// From where on it was in use. None: nobody said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    /// Who spoke or played into it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Party>,
}

impl Entry for Equipment {
    const NAME: &'static str = "equipment";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("type").with(TERM), descriptive("names").with(TEXT), descriptive("brand"),
        descriptive("model"), descriptive("reference"), descriptive("descriptions").with(TEXT),
        descriptive("position").with(POSITION), descriptive("agent").with(PARTY),
    ];
    /// `part` too: one with a duration or a timecode is in one.
    const ELEMENTS: &'static [&'static str] = &["artefact", "part"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/equipment/1.sql")];

    fn check(&self) -> Result<(), String> {
        if self.names.is_empty() && self.equipment_type.is_none() && self.brand.is_none() && self.model.is_none() {
            return Err("a microphone or a device needs a name, a type, a brand or a model".into());
        }
        Term::check("the type", &self.equipment_type)?;
        for (what, texts) in [("a name", &self.names), ("a description", &self.descriptions)] {
            if !texts.is_empty() {
                LanguageText::check_list(what, texts)?;
            }
        }
        for (what, text) in [("the brand", &self.brand), ("the model", &self.model), ("the reference", &self.reference)] {
            check_optional(what, text)?;
        }
        self.position.as_ref().map_or(Ok(()), Position::check)?;
        Party::check_optional("the person or organisation", &self.agent)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let kind = if self.kind == Kind::Microphone { "microphone" } else { "equipment" };
        row.connection.execute("INSERT INTO equipment (entry_id, kind, brand, model, reference) VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, kind, &self.brand, &self.model, &self.reference))?;
        Position::save(&self.position, row, "equipment")?;
        Party::save(row, "agent", &self.agent)?;
        row.save_texts("name", &self.names)?;
        row.save_texts("description", &self.descriptions)?;
        row.save_term("type", &self.equipment_type)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Equipment> {
        let (equipment_type, names, descriptions) = (row.load_term("type")?, row.load_texts("name")?, row.load_texts("description")?);
        let (position, agent) = (Position::load(row, "equipment")?, Party::load(row, "agent")?);
        row.connection.query_row("SELECT kind = 'microphone', brand, model, reference FROM equipment WHERE entry_id = ?1", [row.entry], |columns| {
            let kind = if columns.get(0)? { Kind::Microphone } else { Kind::Equipment };
            Ok(Equipment { kind, equipment_type, names, brand: columns.get(1)?, model: columns.get(2)?, reference: columns.get(3)?, descriptions, position, agent })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = [self.names.as_slice(), &self.descriptions].concat();
        lines.extend([&self.brand, &self.model, &self.reference].into_iter().flatten().map(|text| LanguageText::plain(text)));
        lines.extend(Term::search_line(&self.equipment_type));
        lines.extend(self.agent.iter().flat_map(Party::search_lines));
        lines
    }

    fn to_xml(&self) -> Element {
        // The order of the children is that of the schema.
        let mut element = Element::new("ebucore:artefact").attribute("typeLabel", Some(self.kind.label()));
        let texts = |element: Element, name: &str, texts: &[LanguageText]| texts.iter().fold(element, |element, text| element.child(text.to_xml(name)));
        let optional = |element: Element, name: &str, text: &Option<String>| text.iter().fold(element, |element, text| element.child(Element::new(name).text(text)));
        element = texts(element, "ebucore:artefactName", &self.names);
        element = optional(element, "ebucore:artefactModel", &self.model);
        element = texts(element, "ebucore:artefactDescription", &self.descriptions);
        element = optional(element, "ebucore:artefactBrand", &self.brand);
        if self.equipment_type.is_some() {
            // The schema writes this name in small letters.
            element.push(Term::to_xml(&self.equipment_type, "type", Element::new("ebucore:artefacttype")));
        }
        element = optional(element, "ebucore:artefactReference", &self.reference);
        // An artefact can do without this element, so a person who is left out leaves no trace.
        if self.agent.as_ref().is_some_and(Party::may_leave) {
            element.push(Party::related_agent(&self.agent));
        }
        match &self.position {
            Some(position) => position.hold(element.child(position.start("ebucore:timestamp"))),
            None => element,
        }
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        timeline::find(core, &["artefact"])
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Equipment, String> {
        let label = attribute_of(node, "typeLabel").unwrap_or_default();
        let kind = [Kind::Microphone, Kind::Equipment].into_iter().find(|kind| kind.label().eq_ignore_ascii_case(&label));
        let kind = kind.ok_or_else(|| format!("the artefact {label:?} is out of scope: only a microphone or audio equipment is kept"))?;
        tell_others(node, "artefact", &["type*", "artefactName", "artefactModel", "artefactDescription", "artefactBrand", "artefacttype", "artefactReference", "relatedAgent", "timestamp"], not_read);
        let texts = |name| children_named(node, name).filter_map(LanguageText::from_xml).collect();
        let text = |name| children_named(node, name).find_map(text_of);
        let equipment_type = children_named(node, "artefacttype").next().and_then(|element| {
            // Another program can have the label as the text of the element.
            Term::from_xml(element, "type").or_else(|| text_of(element).map(|label| Term { label: Some(label), ..Term::default() }))
        });
        Ok(Equipment {
            kind,
            equipment_type,
            names: texts("artefactName"),
            brand: text("artefactBrand"),
            model: text("artefactModel"),
            reference: text("artefactReference"),
            descriptions: texts("artefactDescription"),
            position: Position::read(node, children_named(node, "timestamp").next(), None, not_read)?,
            agent: Party::read_beside(node, "relatedAgent", not_read),
        })
    }
}

#[cfg(test)]
#[path = "equipment_tests.rs"]
mod tests;
