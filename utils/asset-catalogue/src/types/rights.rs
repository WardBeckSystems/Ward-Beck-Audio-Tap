// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Rights: the EBUCore element `rights` (EBU (European Broadcasting Union) Tech 3293 §3.10,
//! WardBeckSystems/WBSps.ca-Site-building-tools#185).
//!
//! - Each has an identifier, by which a publication (#187) names the rights that allow it.
//! - They stay in the catalogue: no export profile takes them, and what a file says of rights is never believed (store.rs,
//!   write_back.rs). They go into a document only when somebody declared that they may.
//! - A place where the type and the territories can be checked against the vocabularies of the EBU: `check`, when the
//!   crate of #194 is there.
//!
//! The name of a person or an organisation (`Party`) and the territories are used by the publications and the ratings too.

use crate::entry::{Entry, EntryRow, Tier};
use crate::shared::{check_link, check_optional, check_text, Dates, LanguageText, Term};
use crate::xml::{attribute_of, children_named, elements_at, tell_unread, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The attributes that `Term` reads with the prefix `type`.
pub(super) const TYPE_ATTRIBUTES: [&str; 7] = ["typeLabel", "typeDefinition", "typeLink", "typeSource", "typeNamespace", "typeLanguage", "typeThesaurus"];

fn is_false(value: &bool) -> bool {
    !value
}

/// An organisation or a person, by name. The full record of people is the data type of #173.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Party {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organisation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// A link that is this party: EBUCore entityId.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// True: somebody declared that the name of this person may leave the catalogue. An organisation needs no such word.
    #[serde(skip_serializing_if = "is_false")]
    pub may_leave: bool,
}

impl Party {
    pub(crate) fn check(&self, what: &str) -> Result<(), String> {
        match (&self.organisation, &self.person) {
            (Some(name), None) | (None, Some(name)) => check_text(&format!("the name of {what}"), name)?,
            _ => return Err(format!("{what} is an organisation or a person")),
        }
        if self.may_leave && self.person.is_none() {
            return Err(format!("{what}: may_leave is only for a person"));
        }
        check_link(&format!("the link of {what}"), &self.link)
    }

    /// False: it is a person, and nobody declared that the name may leave.
    pub(crate) fn may_leave(&self) -> bool {
        self.person.is_none() || self.may_leave
    }

    pub(crate) fn name(&self) -> Option<&String> {
        self.organisation.as_ref().or(self.person.as_ref())
    }

    pub(crate) fn to_xml(&self, element: &str) -> Element {
        let details = match &self.person {
            Some(person) => Element::new("ebucore:contactDetails").child(Element::new("ebucore:name").text(person)),
            None => Element::new("ebucore:organisationDetails").child(Element::new("ebucore:organisationName").text(self.organisation.as_deref().unwrap_or_default())),
        };
        Element::new(element).attribute("entityId", self.link.as_ref()).child(details)
    }

    /// Reads a party. A person who comes from a document may not leave again until somebody declares it.
    pub(crate) fn from_xml(node: Node, what: &str, not_read: &mut Vec<String>) -> Option<Party> {
        let names = |path: [&'static str; 2]| elements_at(node, &path).into_iter().filter_map(text_of).collect::<Vec<String>>();
        let (organisations, people) = (names(["organisationDetails", "organisationName"]), names(["contactDetails", "name"]));
        let is_simple = organisations.len() + people.len() == 1 && node.descendants().filter(Node::is_element).count() == 3;
        if !is_simple {
            not_read.push(format!("{what}: more or other than one name"));
        }
        let organisation = organisations.into_iter().next();
        let person = people.into_iter().next().filter(|_| organisation.is_none());
        (organisation.is_some() || person.is_some()).then(|| Party { organisation, person, link: attribute_of(node, "entityId"), may_leave: false })
    }
}

/// Gives a region that is one country or one other territory.
pub(super) fn region_to_xml(name: &str, territory: &Term) -> Element {
    Element::new(name).child(Term::to_xml(&Some(territory.clone()), "type", Element::new("ebucore:country")))
}

/// Reads the countries of these regions. A part of a country is told as not read.
pub(super) fn regions_from_xml(regions: &[Node], what: &str, not_read: &mut Vec<String>) -> Vec<Term> {
    regions.iter().for_each(|region| tell_unread(*region, what, &["country"], &[], not_read));
    regions.iter().flat_map(|region| children_named(*region, "country")).filter_map(|country| Term::from_xml(country, "type")).collect()
}

pub(super) fn check_terms(what: &str, terms: &[Term]) -> Result<(), String> {
    terms.iter().try_for_each(|term| Term::check(what, &Some(term.clone())))
}

/// Keeps a list of terms under the fields `field 0`, `field 1` …
pub(super) fn save_terms(row: &EntryRow, field: &str, terms: &[Term]) -> rusqlite::Result<()> {
    terms.iter().enumerate().try_for_each(|(position, term)| row.save_term(&format!("{field} {position}"), &Some(term.clone())))
}

pub(super) fn load_terms(row: &EntryRow, field: &str) -> rusqlite::Result<Vec<Term>> {
    let mut terms = Vec::new();
    while let Some(term) = row.load_term(&format!("{field} {}", terms.len()))? {
        terms.push(term);
    }
    Ok(terms)
}

/// Checks identifiers that are written in one attribute with a space between two.
pub(super) fn check_references(what: &str, references: &[String]) -> Result<(), String> {
    references.iter().enumerate().try_for_each(|(position, reference)| {
        if references[..position].contains(reference) {
            return Err(format!("{what} has {reference} twice"));
        }
        check_link(what, &Some(reference.clone()))
    })
}

pub(super) fn join_references(references: &[String]) -> Option<String> {
    Some(references.join(" ")).filter(|text| !text.is_empty())
}

pub(super) fn split_references(text: Option<String>) -> Vec<String> {
    text.unwrap_or_default().split_whitespace().map(str::to_string).collect()
}

/// Reads a flag of EBUCore.
pub(super) fn flag(text: Option<String>) -> Option<bool> {
    text.and_then(|text| match text.as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    })
}

/// Whether the content may be processed, and how.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingRestriction {
    pub is_restricted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restrictions: Option<String>,
}

/// One set of rights.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Rights {
    /// The identifier by which a publication names these rights: `urn:…` or `https://…`.
    pub rights_id: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub rights_type: Option<Term>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<LanguageText>,
    /// Where the rights are declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<Party>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copyright_statement: Vec<LanguageText>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exploitation_issues: Vec<LanguageText>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disclaimer: Vec<LanguageText>,
    /// Where the rights apply. Empty: nobody declared it. That does not mean everywhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub territories: Vec<Term>,
    /// When the rights apply. None: nobody declared it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dates: Option<Dates>,
    /// The rightsClearanceFlag of EBUCore, as it was declared. Read its meaning from who declared it: the schema says that it
    /// tells open issues, and the EBUCore ontology says that the rights are cleared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clearance_flag: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processing_restriction: Option<ProcessingRestriction>,
    /// The formats (#178) that the rights are for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub format_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// True: somebody declared that these rights may be in a document. They go into no file in any case.
    #[serde(skip_serializing_if = "is_false")]
    pub may_leave: bool,
}

impl Rights {
    /// Gives each list of texts with its field in the database and its element, in the order of the schema.
    fn statements(&self) -> [(&'static str, &'static str, &Vec<LanguageText>); 3] {
        [
            ("exploitation_issues", "exploitationIssues", &self.exploitation_issues),
            ("copyright_statement", "copyrightStatement", &self.copyright_statement),
            ("disclaimer", "disclaimer", &self.disclaimer),
        ]
    }

    /// Gives where and when the rights apply. None: neither is declared.
    fn coverage_to_xml(&self) -> Option<Element> {
        let mut coverage = Element::new("ebucore:coverage");
        if self.dates.is_some() {
            coverage.push(Element::new("ebucore:temporal").child(Dates::to_xml(&self.dates, Element::new("ebucore:PeriodOfTime"))));
        }
        if !self.territories.is_empty() {
            let location = |territory: &Term| Element::new("ebucore:location").child(region_to_xml("ebucore:region", territory));
            coverage.push(self.territories.iter().map(location).fold(Element::new("ebucore:spatial"), Element::child));
        }
        (self.dates.is_some() || !self.territories.is_empty()).then_some(coverage)
    }

    /// Reads where and when the rights apply.
    fn coverage_from_xml(node: Node, not_read: &mut Vec<String>) -> (Vec<Term>, Option<Dates>) {
        for (path, known) in [
            (&["coverage"][..], &["temporal", "spatial"][..]),
            (&["coverage", "temporal"], &["PeriodOfTime"]),
            (&["coverage", "temporal", "PeriodOfTime"], &[]),
            (&["coverage", "spatial"], &["location"]),
            (&["coverage", "spatial", "location"], &["region"]),
        ] {
            // The attributes of a period are its dates.
            let attributes: &[&str] = if known.is_empty() { &["year", "date", "time", "startYear", "startDate", "startTime", "endYear", "endDate", "endTime", "period"] } else { &[] };
            elements_at(node, path).into_iter().for_each(|element| tell_unread(element, "rights: coverage", known, attributes, not_read));
        }
        let mut periods = elements_at(node, &["coverage", "temporal", "PeriodOfTime"]).into_iter().filter_map(Dates::from_xml);
        let dates = periods.next();
        not_read.extend(periods.map(|_| "rights: coverage, another period".to_string()));
        (regions_from_xml(&elements_at(node, &["coverage", "spatial", "location", "region"]), "rights: coverage", not_read), dates)
    }
}

impl Entry for Rights {
    const NAME: &'static str = "rights";
    const TIER: Tier = Tier::Rights;
    const ELEMENTS: &'static [&'static str] = &["rights"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/rights/1.sql")];

    fn check(&self) -> Result<(), String> {
        if self.rights_id.is_empty() {
            return Err("rights need their identifier (rights_id), by which a publication names them".into());
        }
        check_link("rights_id", &Some(self.rights_id.clone()))?;
        Term::check("the type", &self.rights_type)?;
        for (what, _, texts) in self.statements().into_iter().chain([("the text", "", &self.texts)]) {
            if !texts.is_empty() {
                LanguageText::check_list(what, texts)?;
            }
        }
        check_link("the link", &self.link)?;
        self.holders.iter().try_for_each(|holder| holder.check("a holder of the rights"))?;
        check_terms("a territory", &self.territories)?;
        Dates::check("the dates", &self.dates)?;
        check_optional("the restrictions", &self.processing_restriction.as_ref().and_then(|restriction| restriction.restrictions.clone()))?;
        check_references("format_ids", &self.format_ids)?;
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let restriction = self.processing_restriction.as_ref();
        let is_restricted = restriction.map(|restriction| restriction.is_restricted);
        let restrictions = restriction.and_then(|restriction| restriction.restrictions.as_ref());
        let values = (row.entry, &self.rights_id, &self.link, self.clearance_flag, is_restricted, restrictions, join_references(&self.format_ids), &self.note, self.may_leave);
        row.connection.execute("INSERT INTO rights VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)", values)?;
        for (position, holder) in (0i64..).zip(&self.holders) {
            row.connection.execute("INSERT INTO rights_holder VALUES (?1, ?2, ?3, ?4, ?5, ?6)", (row.entry, position, &holder.organisation, &holder.person, &holder.link, holder.may_leave))?;
        }
        row.save_texts("text", &self.texts)?;
        self.statements().into_iter().try_for_each(|(field, _, texts)| row.save_texts(field, texts))?;
        row.save_term("type", &self.rights_type)?;
        save_terms(row, "territory", &self.territories)?;
        row.save_dates("dates", &self.dates)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Rights> {
        let mut statement = row.connection.prepare("SELECT organisation, person, link, may_leave FROM rights_holder WHERE entry_id = ?1 ORDER BY position")?;
        let holders = statement.query_map([row.entry], |columns| Ok(Party { organisation: columns.get(0)?, person: columns.get(1)?, link: columns.get(2)?, may_leave: columns.get(3)? }))?.collect::<rusqlite::Result<_>>()?;
        let columns = |columns: &rusqlite::Row| {
            let restrictions = columns.get(4)?;
            Ok(Rights {
                rights_id: columns.get(0)?,
                link: columns.get(1)?,
                clearance_flag: columns.get(2)?,
                processing_restriction: columns.get::<_, Option<bool>>(3)?.map(|is_restricted| ProcessingRestriction { is_restricted, restrictions }),
                format_ids: split_references(columns.get(5)?),
                note: columns.get(6)?,
                may_leave: columns.get(7)?,
                ..Rights::default()
            })
        };
        let kept = row.connection.query_row("SELECT rights_id, link, clearance_flag, processing_restriction, processing_restrictions, format_ids, note, may_leave FROM rights WHERE entry_id = ?1", [row.entry], columns)?;
        Ok(Rights {
            holders,
            rights_type: row.load_term("type")?,
            texts: row.load_texts("text")?,
            copyright_statement: row.load_texts("copyright_statement")?,
            exploitation_issues: row.load_texts("exploitation_issues")?,
            disclaimer: row.load_texts("disclaimer")?,
            territories: load_terms(row, "territory")?,
            dates: row.load_dates("dates")?,
            ..kept
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = vec![LanguageText::plain(&self.rights_id)];
        lines.extend(self.texts.iter().chain(self.statements().into_iter().flat_map(|(_, _, texts)| texts)).cloned());
        lines.extend(self.holders.iter().filter_map(Party::name).chain(&self.note).map(|text| LanguageText::plain(text)));
        lines.extend(Term::search_line(&self.rights_type));
        lines
    }

    fn to_xml(&self) -> Element {
        // The order of the schema.
        let mut element = Term::to_xml(&self.rights_type, "type", Element::new("ebucore:rights"))
            .attribute("note", self.note.as_ref())
            .attribute("formatIDRefs", join_references(&self.format_ids))
            .attribute("rightsID", Some(&self.rights_id));
        self.texts.iter().for_each(|text| element.push(text.to_xml("dc:rights")));
        if let Some(link) = &self.link {
            element.push(Element::new("ebucore:rightsLink").text(link));
        }
        self.holders.iter().for_each(|holder| element.push(holder.to_xml("ebucore:rightsHolder")));
        let [issues, copyright, disclaimer] = self.statements().map(|(_, name, texts)| texts.iter().map(move |text| text.to_xml(&format!("ebucore:{name}"))));
        let coverage = self.coverage_to_xml();
        let clearance = self.clearance_flag.map(|flag| Element::new("ebucore:rightsClearanceFlag").text(&flag.to_string()));
        let restriction = self.processing_restriction.as_ref().map(|restriction| Element::new("ebucore:processingRestrictionFlag").attribute("restrictions", restriction.restrictions.as_ref()).text(&restriction.is_restricted.to_string()));
        issues.chain(copyright).chain(coverage).chain(clearance).chain(restriction).chain(disclaimer).fold(element, Element::child)
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Rights, String> {
        let children = ["rights", "rightsLink", "rightsHolder", "exploitationIssues", "copyrightStatement", "coverage", "rightsClearanceFlag", "processingRestrictionFlag", "disclaimer"];
        tell_unread(node, "rights", &children, &[&TYPE_ATTRIBUTES[..], &["note", "formatIDRefs", "rightsID"]].concat(), not_read);
        let texts = |name: &'static str| children_named(node, name).filter_map(LanguageText::from_xml).collect();
        let text = |name: &'static str| children_named(node, name).next().and_then(text_of);
        let (territories, dates) = Rights::coverage_from_xml(node, not_read);
        let restriction = children_named(node, "processingRestrictionFlag").next();
        Ok(Rights {
            rights_id: attribute_of(node, "rightsID").unwrap_or_default(),
            rights_type: Term::from_xml(node, "type"),
            texts: texts("rights"),
            link: text("rightsLink"),
            holders: children_named(node, "rightsHolder").filter_map(|holder| Party::from_xml(holder, "rights: rightsHolder", not_read)).collect(),
            copyright_statement: texts("copyrightStatement"),
            exploitation_issues: texts("exploitationIssues"),
            disclaimer: texts("disclaimer"),
            territories,
            dates,
            clearance_flag: flag(text("rightsClearanceFlag")),
            processing_restriction: restriction.and_then(|restriction| Some(ProcessingRestriction { is_restricted: flag(text_of(restriction))?, restrictions: attribute_of(restriction, "restrictions") })),
            format_ids: split_references(attribute_of(node, "formatIDRefs")),
            note: attribute_of(node, "note"),
            may_leave: false,
        })
    }

    /// Rights are private until somebody declares that they may leave. So is each person who holds them.
    fn may_leave(&self) -> bool {
        self.may_leave && self.holders.iter().all(Party::may_leave)
    }
}

#[cfg(test)]
#[path = "rights_tests.rs"]
mod tests;
