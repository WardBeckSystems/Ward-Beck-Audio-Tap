// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Identifiers: the EBUCore element `identifier` (EBU (European Broadcasting Union) Tech 3293 §3.21,
//! WardBeckSystems/WBSps.ca-Site-building-tools#172).
//!
//! The UUID (Universally Unique Identifier) of the asset is its primary identifier. Every asset has it, and nobody can
//! edit it. The others (ISRC (International Standard Recording Code), EIDR (Entertainment Identifier Registry), house
//! numbers) are entries, each with its scheme.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, TERM};
use crate::shared::{check_link, check_optional, check_text, LanguageText, Term};
use crate::xml::{attribute_of, children_named, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The term "UUID / GUID" of the EBU identifier classification scheme.
pub(crate) const UUID_TERM: &str = "https://www.ebu.ch/metadata/cs/ebu_IdentifierTypeCodeCS.xml#5.1";

/// The organisation that gave an identifier. A person belongs to the data type of people (#173).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attributor {
    pub organisation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// One identifier and its scheme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identifier {
    pub value: String,
    /// Which kind of identifier it is: EBUCore typeLabel and typeLink.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<Term>,
    /// How the identifier is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Term>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributor: Option<Attributor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Entry for Identifier {
    const NAME: &'static str = "identifiers";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("value"), descriptive("scheme").with(TERM), descriptive("format").with(TERM),
        descriptive("attributor").with(&[descriptive("organisation"), descriptive("link")]), descriptive("note"),
    ];
    const ELEMENTS: &'static [&'static str] = &["identifier"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/identifiers/1.sql")];

    fn check(&self) -> Result<(), String> {
        check_text("the identifier", &self.value)?;
        if self.value != self.value.trim() || self.value.contains(['\n', '\t']) {
            return Err("the identifier has spaces around it or a line break".into());
        }
        if self.scheme.is_none() {
            return Err(format!("{:?} needs its scheme: a label such as ISRC, or a link", self.value));
        }
        Term::check("the scheme", &self.scheme)?;
        Term::check("the format", &self.format)?;
        if let Some(attributor) = &self.attributor {
            check_text("the organisation", &attributor.organisation)?;
            check_link("the link of the organisation", &attributor.link)?;
        }
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let organisation = self.attributor.as_ref().map(|attributor| &attributor.organisation);
        let link = self.attributor.as_ref().and_then(|attributor| attributor.link.as_ref());
        row.connection.execute("INSERT INTO identifier VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, &self.value, organisation, link, &self.note))?;
        row.save_term("scheme", &self.scheme)?;
        row.save_term("format", &self.format)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Identifier> {
        let (scheme, format) = (row.load_term("scheme")?, row.load_term("format")?);
        row.connection.query_row("SELECT value, attributor_organisation, attributor_link, note FROM identifier WHERE entry_id = ?1", [row.entry], |columns| {
            let (organisation, link): (Option<String>, _) = (columns.get(1)?, columns.get(2)?);
            Ok(Identifier { value: columns.get(0)?, scheme, format, attributor: organisation.map(|organisation| Attributor { organisation, link }), note: columns.get(3)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = vec![LanguageText::plain(&self.value)];
        lines.extend(Term::search_line(&self.scheme));
        lines.extend(self.attributor.as_ref().map(|attributor| LanguageText::plain(&attributor.organisation)));
        lines.extend(self.note.as_deref().map(LanguageText::plain));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Term::to_xml(&self.format, "format", Term::to_xml(&self.scheme, "type", Element::new("ebucore:identifier")));
        let element = element.attribute("note", self.note.as_ref()).child(Element::new("dc:identifier").text(&self.value));
        let Some(attributor) = &self.attributor else { return element };
        let name = Element::new("ebucore:organisationName").text(&attributor.organisation);
        element.child(Element::new("ebucore:attributor").attribute("entityId", attributor.link.as_ref()).child(Element::new("ebucore:organisationDetails").child(name)))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Identifier, String> {
        let value = children_named(node, "identifier").next().and_then(text_of).ok_or("an identifier with no value")?;
        let attributor = children_named(node, "attributor").next().and_then(|attributor| {
            let names: Vec<String> = children_named(attributor, "organisationDetails").flat_map(|details| children_named(details, "organisationName")).filter_map(text_of).collect();
            if names.len() != 1 || attributor.descendants().filter(Node::is_element).count() > 3 {
                not_read.push(format!("identifier {value}: attributor, more than the name of an organisation"));
            }
            Some(Attributor { organisation: names.into_iter().next()?, link: attribute_of(attributor, "entityId") })
        });
        Ok(Identifier { value, scheme: Term::from_xml(node, "type"), format: Term::from_xml(node, "format"), attributor, note: attribute_of(node, "note") })
    }

    fn always(asset: &str) -> Vec<Identifier> {
        let scheme = Term { label: Some("UUID".into()), link: Some(UUID_TERM.into()), ..Term::default() };
        vec![Identifier { value: format!("urn:uuid:{asset}"), scheme: Some(scheme), format: None, attributor: None, note: None }]
    }
}

#[cfg(test)]
#[path = "identifiers_tests.rs"]
mod tests;
