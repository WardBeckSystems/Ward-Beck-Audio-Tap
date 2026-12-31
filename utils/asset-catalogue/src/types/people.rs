// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! People and organisations: the EBUCore elements `creator`, `contributor` and `publisher` (EBU (European Broadcasting
//! Union) Tech 3293 §3.12 and §3.13, WardBeckSystems/WBSps.ca-Site-building-tools#173).
//!
//! ```json
//! {"kind": "contributor", "party": {"who": "person", "agreed": true, "link": "urn:uuid:…",
//!   "names": [{"text": "…", "type": {"label": "Display name"}}],
//!   "roles": [{"label": "Artist / Performer", "link": "https://www.ebu.ch/metadata/cs/ebu_RoleCodeCS.xml#25.8"}]}}
//! ```
//!
//! **The name of a person is personal data.** It goes into a document or a file only with `agreed: true`: the person
//! agreed to be named there. It is the same declaration as in the capture context of a recording
//! (WardBeckSystems/WBSps.ca-Site-building-tools#142). Without it the name is kept and shown here, and stays here. A
//! document cannot say that somebody agreed, so a person who is read from one has to be declared here again.
//!
//! `Party` is also who stands beside a value of another type: who wrote a tag (subjects.rs) or a description
//! (descriptions.rs), who did an action (events.rs), who wrote or spoke a line (text_lines.rs), who used a microphone
//! (equipment.rs). **There a person who did not agree is left out, and the value leaves without that person.** Three
//! values stay as a whole: one of this file, which is nothing but the person; a rating (ratings.rs), which would mislead
//! without who gave it; and rights (rights.rs), which would without their holder.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY};
use crate::shared::{check_language, check_link, check_text, read_link, LanguageText, Term};
use crate::xml::{children_named, tell_others, Element};
use roxmltree::Node;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// The parts of a name in EBUCore, each with its term of the EBU name type classification scheme.
const NAME_PARTS: [(&str, &str, &str); 3] = [
    ("givenName", "Given Name", "https://www.ebu.ch/metadata/cs/ebu_NameTypeCS.xml#2"),
    ("otherGivenName", "Middle Name", "https://www.ebu.ch/metadata/cs/ebu_NameTypeCS.xml#3"),
    ("familyName", "Family Name", "https://www.ebu.ch/metadata/cs/ebu_NameTypeCS.xml#4"),
];

/// A name, and what it is for: a display name, a name for print.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Name {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub text: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub name_type: Option<Term>,
}

impl Name {
    pub fn check(what: &str, names: &[Name]) -> Result<(), String> {
        names.iter().try_for_each(|name| {
            check_text(what, &name.text)?;
            check_language(&name.language)?;
            Term::check(&format!("the type of {what}"), &name.name_type)
        })
    }

    /// Keeps the names of `field`: the texts, and the type of each.
    pub fn save(row: &EntryRow, field: &str, names: &[Name]) -> rusqlite::Result<()> {
        row.save_texts(field, &names.iter().map(Name::line).collect::<Vec<_>>())?;
        names.iter().enumerate().try_for_each(|(position, name)| row.save_term(&format!("{field} {position} type"), &name.name_type))
    }

    pub fn load(row: &EntryRow, field: &str) -> rusqlite::Result<Vec<Name>> {
        let texts = row.load_texts(field)?.into_iter().enumerate();
        texts.map(|(position, text)| Ok(Name { language: text.language, text: text.text, name_type: row.load_term(&format!("{field} {position} type"))? })).collect()
    }

    pub fn to_xml(&self, name: &str) -> Element {
        Term::to_xml(&self.name_type, "type", self.line().to_xml(name))
    }

    pub fn from_xml(node: Node) -> Option<Name> {
        LanguageText::from_xml(node).map(|text| Name { language: text.language, text: text.text, name_type: Term::from_xml(node, "type") })
    }

    /// Gives the name without its type.
    pub fn line(&self) -> LanguageText {
        LanguageText { language: self.language.clone(), text: self.text.clone() }
    }
}

/// What a party is. A group such as an orchestra is a `Person` with a type: its name can be that of its people.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    /// EBUCore contactDetails.
    Person,
    /// EBUCore organisationDetails.
    Organisation,
}

/// A person, a group or an organisation: the EBUCore type entityType.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Party {
    pub who: Who,
    /// Empty only when the link says who it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<Name>,
    /// Which kind of person or organisation: `orchestra`, `Broadcaster`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub party_type: Option<Term>,
    /// The identifier of this party, the same on each asset: EBUCore entityId.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<Term>,
    /// The person agreed to be named in documents and files. False: nobody declared that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
}

impl Party {
    /// Tells whether the party may be named outside the catalogue.
    pub fn may_leave(&self) -> bool {
        self.who == Who::Organisation || self.agreed
    }

    pub fn check(&self, what: &str) -> Result<(), String> {
        if self.names.is_empty() && self.link.is_none() {
            return Err(format!("{what} needs a name or a link"));
        }
        if self.who == Who::Organisation && self.agreed {
            return Err(format!("{what}: agreed is only for a person"));
        }
        Name::check(&format!("the name of {what}"), &self.names)?;
        Term::check(&format!("the type of {what}"), &self.party_type)?;
        check_link(&format!("the link of {what}"), &self.link)?;
        self.roles.iter().try_for_each(|role| Term::check(&format!("a role of {what}"), &Some(role.clone())))
    }

    pub fn check_optional(what: &str, party: &Option<Party>) -> Result<(), String> {
        party.as_ref().map_or(Ok(()), |party| party.check(what))
    }

    /// Keeps the party of `field`, when there is one.
    pub fn save(row: &EntryRow, field: &str, party: &Option<Party>) -> rusqlite::Result<()> {
        let Some(party) = party else { return Ok(()) };
        let who = if party.who == Who::Person { "person" } else { "organisation" };
        row.connection.execute("INSERT INTO party VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, field, who, &party.link, party.agreed))?;
        Name::save(row, &format!("{field} name"), &party.names)?;
        row.save_term(&format!("{field} type"), &party.party_type)?;
        party.roles.iter().enumerate().try_for_each(|(position, role)| row.save_term(&format!("{field} role {position}"), &Some(role.clone())))
    }

    pub fn load(row: &EntryRow, field: &str) -> rusqlite::Result<Option<Party>> {
        let sql = "SELECT who = 'person', link, agreed FROM party WHERE entry_id = ?1 AND field = ?2";
        let kept: Option<(bool, Option<String>, bool)> = row.connection.query_row(sql, (row.entry, field), |columns| Ok((columns.get(0)?, columns.get(1)?, columns.get(2)?))).optional()?;
        let Some((person, link, agreed)) = kept else { return Ok(None) };
        let roles = (0..).map_while(|position: usize| row.load_term(&format!("{field} role {position}")).transpose()).collect::<rusqlite::Result<_>>()?;
        let who = if person { Who::Person } else { Who::Organisation };
        Ok(Some(Party { who, names: Name::load(row, &format!("{field} name"))?, party_type: row.load_term(&format!("{field} type"))?, link, roles, agreed }))
    }

    /// Gives the element `name` with this party. The caller asks `may_leave` first.
    pub(crate) fn to_xml(&self, name: &str) -> Element {
        let (details, name_element) = if self.who == Who::Person { ("ebucore:contactDetails", "ebucore:name") } else { ("ebucore:organisationDetails", "ebucore:organisationName") };
        let details = self.names.iter().fold(Term::to_xml(&self.party_type, "type", Element::new(details)), |details, name| details.child(name.to_xml(name_element)));
        let element = Element::new(name).attribute("entityId", self.link.as_ref()).child(details);
        self.roles.iter().fold(element, |element, role| element.child(Term::to_xml(&Some(role.clone()), "type", Element::new("ebucore:role"))))
    }

    /// Adds who wrote the value of `element`. A person who did not agree to be named is left out; the value stays.
    pub fn add_attributor(attributor: &Option<Party>, element: Element) -> Element {
        match attributor {
            Some(party) if party.may_leave() => element.child(party.to_xml("ebucore:attributor")),
            _ => element,
        }
    }

    /// Gives the element `relatedAgent`, by the same rule. It is empty when there is nobody to name: an action and a line of
    /// text must have it.
    pub fn related_agent(agent: &Option<Party>) -> Element {
        match agent {
            Some(party) if party.may_leave() => party.to_xml("ebucore:relatedAgent"),
            _ => Element::new("ebucore:relatedAgent"),
        }
    }

    /// Reads the party beside a value, in the child `attributor`, `relatedAgent` or `ratingProvider` of `node`. One that cannot be kept is
    /// told, and so is a second one; the value stays.
    pub fn read_beside(node: Node, name: &'static str, not_read: &mut Vec<String>) -> Option<Party> {
        // An empty `relatedAgent` only says that there is nobody to name.
        let mut all = children_named(node, name).filter(|party| name != "relatedAgent" || party.has_children() || party.attributes().next().is_some());
        let first = all.next()?;
        if all.next().is_some() {
            not_read.push(format!("{name}: not kept: a second one"));
        }
        let party = Party::from_xml(first, not_read).and_then(|party| party.check(name).map(|()| party));
        party.map_err(|reason| not_read.push(reason)).ok()
    }

    /// Reads each party in the children `name` of `node`. One that cannot be kept is told.
    pub(crate) fn read_each(node: Node, name: &'static str, not_read: &mut Vec<String>) -> Vec<Party> {
        let read = |party| Party::from_xml(party, not_read).and_then(|party| party.check(name).map(|()| party)).map_err(|reason| not_read.push(reason)).ok();
        children_named(node, name).filter_map(read).collect()
    }

    /// Reads a party. Nobody has agreed yet: a document does not say it. A lost part is told without its value.
    pub(crate) fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Party, String> {
        let what = node.tag_name().name();
        let mut all = children_named(node, "contactDetails").chain(children_named(node, "organisationDetails"));
        let Some(details) = all.next() else { return Party::from_link(node, not_read) };
        if all.next().is_some() {
            not_read.push(format!("{what}: not kept: a second person or organisation in one element"));
        }
        let who = if details.tag_name().name() == "contactDetails" { Who::Person } else { Who::Organisation };
        let mut names: Vec<Name> = children_named(details, if who == Who::Person { "name" } else { "organisationName" }).filter_map(Name::from_xml).collect();
        for (part, label, link) in NAME_PARTS {
            let term = Term { label: Some(label.into()), link: Some(link.into()), ..Term::default() };
            names.extend(children_named(details, part).filter_map(Name::from_xml).map(|name| Name { name_type: Some(term.clone()), ..name }));
        }
        tell_others(node, what, &["entityId", "contactDetails", "organisationDetails", "role"], not_read);
        tell_others(details, what, &["type*", "name", "givenName", "otherGivenName", "familyName", "contactId", "organisationName", "organisationId"], not_read);
        for role in children_named(node, "role") {
            tell_others(role, what, &["type*"], not_read);
        }
        let own_link = read_link(details, if who == Who::Person { "contactId" } else { "organisationId" }, not_read);
        let link = read_link(node, "entityId", not_read);
        if link.is_some() && own_link.is_some() && link != own_link {
            not_read.push(format!("{what}: not kept: a second identifier"));
        }
        let roles = children_named(node, "role").filter_map(|role| Term::from_xml(role, "type")).collect();
        Ok(Party { who, names, party_type: Term::from_xml(details, "type"), link: link.or(own_link), roles, agreed: false })
    }

    /// Reads a party that is only its identifier, as Tech 3293 §3.27 has it. It counts as a person: nothing says that it is
    /// an organisation, and a person stays private.
    fn from_link(node: Node, not_read: &mut Vec<String>) -> Result<Party, String> {
        let what = node.tag_name().name();
        let link = read_link(node, "entityId", not_read);
        if link.is_none() {
            return Err(format!("{what}: it has no person and no organisation"));
        }
        tell_others(node, what, &["entityId", "role"], not_read);
        let roles = children_named(node, "role").filter_map(|role| Term::from_xml(role, "type")).collect();
        Ok(Party { who: Who::Person, names: Vec::new(), party_type: None, link, roles, agreed: false })
    }

    /// Gives the names and the roles for the search.
    pub fn search_lines(&self) -> Vec<LanguageText> {
        let roles = self.roles.iter().filter_map(|role| Term::search_line(&Some(role.clone())));
        self.names.iter().map(Name::line).chain(roles).collect()
    }
}

/// Which of the three elements it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Creator,
    Contributor,
    Publisher,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Creator => "creator",
            Kind::Contributor => "contributor",
            Kind::Publisher => "publisher",
        }
    }
}

/// One person, group or organisation with what it did for the asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub kind: Kind,
    pub party: Party,
}

impl Entry for Person {
    const NAME: &'static str = "people";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[descriptive("kind"), descriptive("party").with(PARTY)];
    const ELEMENTS: &'static [&'static str] = &["creator", "contributor", "publisher"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/people/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&["creator", "contributor", "publisher"]);

    fn check(&self) -> Result<(), String> {
        self.party.check(&format!("the {}", self.kind.name()))?;
        // The other two elements are a role by themselves.
        if self.kind == Kind::Contributor && self.party.roles.is_empty() {
            return Err("a contributor needs a role".into());
        }
        Ok(())
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO person VALUES (?1, ?2)", (row.entry, self.kind.name()))?;
        Party::save(row, "party", &Some(self.party.clone()))
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Person> {
        let kind: String = row.connection.query_row("SELECT kind FROM person WHERE entry_id = ?1", [row.entry], |columns| columns.get(0))?;
        let kind = [Kind::Creator, Kind::Publisher].into_iter().find(|known| known.name() == kind).unwrap_or(Kind::Contributor);
        Ok(Person { kind, party: Party::load(row, "party")?.ok_or(rusqlite::Error::QueryReturnedNoRows)? })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        self.party.search_lines()
    }

    fn to_xml(&self) -> Element {
        self.party.to_xml(&format!("ebucore:{}", self.kind.name()))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Person, String> {
        let kind = match node.tag_name().name() {
            "creator" => Kind::Creator,
            "publisher" => Kind::Publisher,
            _ => Kind::Contributor,
        };
        Ok(Person { kind, party: Party::from_xml(node, not_read)? })
    }

    fn may_leave(&self) -> bool {
        self.party.may_leave()
    }
}

#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;
