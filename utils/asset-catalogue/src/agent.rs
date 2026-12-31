// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The person or the organisation beside a value: who spoke, who wrote a note, who used a microphone. It is the EBUCore
//! element `relatedAgent` (EBU (European Broadcasting Union) Tech 3293 §3.27), with a name and a link and nothing more. The
//! people and organisations of the asset itself are a data type of their own (WardBeckSystems/WBSps.ca-Site-building-tools#173).
//!
//! The name of a person is personal data. A value with a person goes into no document and no file until somebody declares
//! that the person is public.

use crate::entry::{Entry, EntryRow};
use crate::error::{refused, Result};
use crate::shared::{check_link, check_optional};
use crate::xml::{attribute_of, children_named, text_of, Element};
use roxmltree::Node;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Person,
    Organisation,
}

/// Who it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub kind: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The identifier of this person or organisation, as a link: EBUCore entityId.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Somebody declared that this person may be named outside the catalogue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declared_public: bool,
}

impl Agent {
    pub fn check(agent: &Option<Agent>) -> std::result::Result<(), String> {
        let Some(agent) = agent else { return Ok(()) };
        if agent.name.is_none() && agent.link.is_none() {
            return Err("a person or an organisation needs a name or a link".into());
        }
        if agent.kind == AgentKind::Organisation && agent.declared_public {
            return Err("declared_public is only for a person".into());
        }
        check_optional("the name of the person or the organisation", &agent.name)?;
        check_link("the link of the person or the organisation", &agent.link)
    }

    /// Tells whether a value with this agent may leave the catalogue.
    pub fn may_leave(agent: &Option<Agent>) -> bool {
        agent.as_ref().is_none_or(|agent| agent.kind == AgentKind::Organisation || agent.declared_public)
    }

    /// Refuses a value that the asset has already with its person declared public. Why: a document does not say who was
    /// declared, so the document of an asset, read back, would add each of these values again.
    pub fn check_not_kept<Kind: Entry + Clone + PartialEq>(value: &Kind, agent: fn(&mut Kind) -> &mut Option<Agent>, connection: &Connection, asset: &str) -> Result<()> {
        let mut declared = value.clone();
        match agent(&mut declared) {
            Some(agent) if agent.kind == AgentKind::Person && !agent.declared_public => agent.declared_public = true,
            _ => return Ok(()),
        }
        let mut statement = connection.prepare("SELECT entry_id FROM entry WHERE asset_uuid = ?1 AND data_type = ?2")?;
        let entries: Vec<i64> = statement.query_map((asset, Kind::NAME), |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        for entry in entries {
            if Kind::load(&EntryRow { connection, entry })? == declared {
                return refused(format!("{}: the asset has this value already, with its person declared public", Kind::NAME));
            }
        }
        Ok(())
    }

    /// Gives the name for the search.
    pub fn search_line(agent: &Option<Agent>) -> Option<crate::shared::LanguageText> {
        agent.as_ref()?.name.as_deref().map(crate::shared::LanguageText::plain)
    }

    /// Gives `relatedAgent`. With no agent it is empty: some elements must have it.
    pub fn to_xml(agent: &Option<Agent>) -> Element {
        let element = Element::new("ebucore:relatedAgent");
        let Some(agent) = agent else { return element };
        let (details, name) = match agent.kind {
            AgentKind::Person => ("ebucore:contactDetails", "ebucore:name"),
            AgentKind::Organisation => ("ebucore:organisationDetails", "ebucore:organisationName"),
        };
        let details = Element::new(details);
        element.attribute("entityId", agent.link.as_ref()).child(match &agent.name {
            Some(text) => details.child(Element::new(name).text(text)),
            None => details,
        })
    }

    /// Reads the first `relatedAgent` in `node`. A document does not say whether a person was declared public, so none is.
    pub fn from_xml(node: Node, not_read: &mut Vec<String>) -> Option<Agent> {
        let mut agents = children_named(node, "relatedAgent").filter(|agent| agent.has_children() || agent.attributes().next().is_some());
        let first = agents.next()?;
        let organisation = children_named(first, "organisationDetails").next();
        let person = children_named(first, "contactDetails").next();
        let (kind, name) = match (person, organisation) {
            (None, Some(organisation)) => (AgentKind::Organisation, children_named(organisation, "organisationName").find_map(text_of)),
            _ => (AgentKind::Person, person.and_then(|person| children_named(person, "name").find_map(text_of))),
        };
        // The details and the name in them.
        let kept = usize::from(person.or(organisation).is_some()) + usize::from(name.is_some());
        if agents.next().is_some() || first.descendants().filter(Node::is_element).count() > 1 + kept {
            not_read.push(format!("{}: relatedAgent, more than one name", node.tag_name().name()));
        }
        let agent = Agent { kind, name, link: attribute_of(first, "entityId"), declared_public: false };
        (agent.name.is_some() || agent.link.is_some()).then_some(agent)
    }

    /// Keeps the agent in the row of `table`, which has these columns and is there already.
    pub fn save(agent: &Option<Agent>, row: &EntryRow, table: &'static str) -> rusqlite::Result<()> {
        let Some(agent) = agent else { return Ok(()) };
        let kind = if agent.kind == AgentKind::Person { "person" } else { "organisation" };
        let sql = format!("UPDATE {table} SET agent_kind = ?2, agent_name = ?3, agent_link = ?4, agent_declared_public = ?5 WHERE entry_id = ?1");
        row.connection.execute(&sql, (row.entry, kind, &agent.name, &agent.link, agent.declared_public)).map(|_| ())
    }

    pub fn load(row: &EntryRow, table: &'static str) -> rusqlite::Result<Option<Agent>> {
        let sql = format!("SELECT agent_kind = 'person', agent_name, agent_link, agent_declared_public FROM {table} WHERE entry_id = ?1 AND agent_kind IS NOT NULL");
        let read = |columns: &rusqlite::Row| {
            let kind = if columns.get(0)? { AgentKind::Person } else { AgentKind::Organisation };
            Ok(Agent { kind, name: columns.get(1)?, link: columns.get(2)?, declared_public: columns.get(3)? })
        };
        row.connection.query_row(&sql, [row.entry], read).optional()
    }
}
