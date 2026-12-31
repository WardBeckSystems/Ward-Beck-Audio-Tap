// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The publication history: what was published, when, where, in which format and under which rights. It is the EBUCore
//! element `publicationHistory` (EBU (European Broadcasting Union) Tech 3293 §3.10 and §3.15,
//! WardBeckSystems/WBSps.ca-Site-building-tools#187).
//!
//! It is a record of what happened, for the as-run log (#169) to write. No person types it. What is planned is the data
//! type of planning.rs (#188), with the same `PublicationEvent`.
//!
//! An event names its format (#178) and its rights (#185) by their identifiers. An event after midnight has its own date,
//! and the date of the schedule that it belongs to.

use super::rights::{check_references, check_terms, flag, join_references, load_terms, region_to_xml, regions_from_xml, save_terms, split_references, TYPE_ATTRIBUTES};
use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, rights, Field, TERM};
use crate::shared::{check_link, check_optional, is_date, is_time, LanguageText, Term};
use crate::xml::{attribute_of, children_named, elements_at, is_ebucore, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

pub(super) const SECONDS_IN_A_DAY: f64 = 86_400.0;

/// A service, a medium or a channel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Outlet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The link that is this outlet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub outlet_type: Option<Term>,
}

/// One publication, planned or done.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PublicationEvent {
    /// The identifier of the event: `urn:…` or `https://…`.
    pub event_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The day on the calendar: `2026-12-31`.
    pub date: String,
    /// The time of day: `00:03:10-05:00`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// How long it is, as ISO (International Organization for Standardization) 8601 says: `PT58M30S`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    /// The day of the schedule that it belongs to: that of `date`, or the one before when it is after midnight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<Outlet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium: Option<Outlet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<Outlet>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Term>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_showing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_showing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_production: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The identifier of the technical format (#178).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_id: Option<String>,
    /// The identifiers of the rights (#185) that allow it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rights_ids: Vec<String>,
    /// The identifiers of other events: for a publication, the planned event that it carries out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related_event_ids: Vec<String>,
}

/// Gives the seconds in a duration of days, hours, minutes and seconds: `PT58M30S`. None: it is not one. Months and years
/// are not either, because they have no fixed length.
pub(super) fn seconds_of_duration(text: &str) -> Option<f64> {
    let (days, time) = match text.strip_prefix('P')?.split_once('T') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text.strip_prefix('P')?, ""),
    };
    let (mut rest, mut seconds) = (days.to_string() + time, 0.0);
    // Each unit is there once, in this order. `D` comes before the `T`, and the others after it.
    for (unit, length, place) in [('D', SECONDS_IN_A_DAY, days), ('H', 3600.0, time), ('M', 60.0, time), ('S', 1.0, time)] {
        if !place.contains(unit) {
            continue;
        }
        let (number, after) = rest.split_once(unit)?;
        let is_number = number.bytes().all(|byte| byte.is_ascii_digit() || (byte == b'.' && unit == 'S')) && number.starts_with(|digit: char| digit.is_ascii_digit()) && !number.ends_with('.');
        seconds += number.parse::<f64>().ok().filter(|_| is_number)? * length;
        rest = after.to_string();
    }
    (rest.is_empty() && text.len() > 1).then_some(seconds)
}

/// Gives the number of a day, counted from a fixed one, for the difference between two days.
pub(super) fn number_of_day(date: &str) -> Option<i64> {
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    // The year starts in March here, so that the leap day is its last one.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    Some(365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day)
}

impl Outlet {
    fn check(what: &str, outlet: &Option<Outlet>) -> Result<(), String> {
        let Some(outlet) = outlet else { return Ok(()) };
        if *outlet == Outlet::default() {
            return Err(format!("{what} needs a name, a link or a type"));
        }
        check_optional(what, &outlet.name)?;
        check_link(&format!("the link of {what}"), &outlet.link)?;
        Term::check(&format!("the type of {what}"), &outlet.outlet_type)
    }

    /// Reads a medium or a channel, whose name is the text of the element, or a service, whose name is in a child.
    fn from_xml(event: Node, element: &'static str, link: &str, not_read: &mut Vec<String>) -> Option<Outlet> {
        let node = children_named(event, element).next()?;
        let (names, children) = if element == "publicationService" { (elements_at(node, &["publicationServiceName"]), &["publicationServiceName"][..]) } else { (vec![node], &[][..]) };
        tell_others(node, element, &[children, &TYPE_ATTRIBUTES[..], &[link]].concat(), not_read);
        Some(Outlet { name: names.first().copied().and_then(text_of), link: attribute_of(node, link), outlet_type: Term::from_xml(node, "type") }).filter(|outlet| *outlet != Outlet::default())
    }
}

impl PublicationEvent {
    pub(super) fn check(&self) -> Result<(), String> {
        if self.event_id.is_empty() {
            return Err("the event needs its identifier (event_id)".into());
        }
        check_link("event_id", &Some(self.event_id.clone()))?;
        check_optional("the name of the event", &self.name)?;
        // A date with a zone would give the zone twice.
        let is_day = |date: &str| date.len() == 10 && is_date(date);
        if !is_day(&self.date) {
            return Err(format!("date {:?} is not a day such as 2026-12-31", self.date));
        }
        if self.time.as_ref().is_some_and(|time| !is_time(time)) {
            return Err("time is not in the form 23:15:00 or 23:15:00-05:00".into());
        }
        if self.duration.as_ref().is_some_and(|duration| seconds_of_duration(duration).is_none()) {
            return Err("duration is not in the form PT58M30S".into());
        }
        if let Some(schedule_date) = &self.schedule_date {
            let days = number_of_day(&self.date).zip(number_of_day(schedule_date).filter(|_| is_day(schedule_date))).map(|(date, schedule)| date - schedule);
            if !matches!(days, Some(0 | 1)) {
                return Err("schedule_date is the day of date, or the one before for an event after midnight".into());
            }
        }
        let outlets = [("the service", &self.service), ("the medium", &self.medium), ("the channel", &self.channel)];
        if outlets.iter().all(|(_, outlet)| outlet.is_none()) {
            return Err("the event says nowhere where: it needs a channel, a service or a medium".into());
        }
        outlets.into_iter().try_for_each(|(what, outlet)| Outlet::check(what, outlet))?;
        check_terms("a region", &self.regions)?;
        check_optional("the note", &self.note)?;
        check_link("format_id", &self.format_id)?;
        check_references("rights_ids", &self.rights_ids)?;
        check_references("related_event_ids", &self.related_event_ids)
    }

    /// Keeps the event in `table`, the table of its data type.
    pub(super) fn save(&self, row: &EntryRow, table: &str) -> rusqlite::Result<()> {
        let name = |outlet: &Option<Outlet>| outlet.as_ref().and_then(|outlet| outlet.name.clone());
        let link = |outlet: &Option<Outlet>| outlet.as_ref().and_then(|outlet| outlet.link.clone());
        row.connection.execute(
            &format!("INSERT INTO {table} VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)"),
            rusqlite::params![
                row.entry, self.event_id, self.name, self.date, self.time, self.duration, self.schedule_date, name(&self.service), link(&self.service), name(&self.medium), link(&self.medium), name(&self.channel), link(&self.channel),
                self.first_showing, self.last_showing, self.live, self.live_production, self.free, self.note, self.format_id, join_references(&self.rights_ids), join_references(&self.related_event_ids)
            ],
        )?;
        for (field, outlet) in [("service", &self.service), ("medium", &self.medium), ("channel", &self.channel)] {
            row.save_term(field, &outlet.as_ref().and_then(|outlet| outlet.outlet_type.clone()))?;
        }
        save_terms(row, "region", &self.regions)
    }

    pub(super) fn load(row: &EntryRow, table: &str) -> rusqlite::Result<PublicationEvent> {
        let types = [row.load_term("service")?, row.load_term("medium")?, row.load_term("channel")?];
        let regions = load_terms(row, "region")?;
        row.connection.query_row(&format!("SELECT * FROM {table} WHERE entry_id = ?1"), [row.entry], |columns| {
            let [service, medium, channel] = types;
            let outlet = |kind: &str, outlet_type| {
                let outlet = Outlet { name: columns.get(format!("{kind}_name").as_str())?, link: columns.get(format!("{kind}_link").as_str())?, outlet_type };
                Ok::<_, rusqlite::Error>(Some(outlet).filter(|outlet| *outlet != Outlet::default()))
            };
            Ok(PublicationEvent {
                event_id: columns.get("event_id")?,
                name: columns.get("name")?,
                date: columns.get("date")?,
                time: columns.get("time")?,
                duration: columns.get("duration")?,
                schedule_date: columns.get("schedule_date")?,
                service: outlet("service", service)?,
                medium: outlet("medium", medium)?,
                channel: outlet("channel", channel)?,
                regions,
                first_showing: columns.get("first_showing")?,
                last_showing: columns.get("last_showing")?,
                live: columns.get("live")?,
                live_production: columns.get("live_production")?,
                free: columns.get("free")?,
                note: columns.get("note")?,
                format_id: columns.get("format_id")?,
                rights_ids: split_references(columns.get("rights_ids")?),
                related_event_ids: split_references(columns.get("related_events")?),
            })
        })
    }

    pub(super) fn search_lines(&self) -> Vec<LanguageText> {
        let names = [&self.service, &self.medium, &self.channel].into_iter().filter_map(|outlet| outlet.as_ref()?.name.as_ref());
        [&self.event_id, &self.date].into_iter().chain(&self.name).chain(names).chain(&self.note).map(|text| LanguageText::plain(text)).collect()
    }

    pub(super) fn to_xml(&self) -> Element {
        let mut element = Element::new("ebucore:publicationEvent")
            .attribute("publicationEventId", Some(&self.event_id))
            .attribute("publicationEventName", self.name.as_ref())
            .attribute("firstShowing", self.first_showing)
            .attribute("lastShowing", self.last_showing)
            .attribute("live", self.live)
            .attribute("liveProduction", self.live_production)
            .attribute("free", self.free)
            .attribute("note", self.note.as_ref())
            .attribute("formatIdRef", self.format_id.as_ref())
            .attribute("rightsIDRefs", join_references(&self.rights_ids));
        // The order of the schema.
        for (name, value) in [("ebucore:publicationDate", Some(&self.date)), ("ebucore:publicationTime", self.time.as_ref()), ("ebucore:publicationDuration", self.duration.as_ref()), ("ebucore:scheduleDate", self.schedule_date.as_ref())] {
            if let Some(value) = value {
                element.push(Element::new(name).text(value));
            }
        }
        let outlet = |name: &str, link: &str, outlet: &Outlet| Term::to_xml(&outlet.outlet_type, "type", Element::new(name).attribute(link, outlet.link.as_ref()));
        if let Some(service) = &self.service {
            let name = service.name.iter().map(|name| Element::new("ebucore:publicationServiceName").text(name));
            element.push(name.fold(outlet("ebucore:publicationService", "serviceId", service), Element::child));
        }
        for (name, link, one) in [("ebucore:publicationMedium", "publicationMediumId", &self.medium), ("ebucore:publicationChannel", "publicationChannelId", &self.channel)] {
            if let Some(one) = one {
                element.push(outlet(name, link, one).text(one.name.as_deref().unwrap_or_default()));
            }
        }
        self.regions.iter().for_each(|region| element.push(region_to_xml("ebucore:publicationRegion", region)));
        let related = self.related_event_ids.iter().map(|event| Element::new("ebucore:relatedPublicationEvent").attribute("publicationEventId", Some(event)));
        related.fold(element, Element::child)
    }

    pub(super) fn from_xml(node: Node, not_read: &mut Vec<String>) -> PublicationEvent {
        let children = ["publicationDate", "publicationTime", "publicationDuration", "scheduleDate", "publicationService", "publicationMedium", "publicationChannel", "publicationRegion", "relatedPublicationEvent"];
        let attributes = ["publicationEventId", "publicationEventName", "firstShowing", "lastShowing", "live", "liveProduction", "free", "note", "formatIdRef", "rightsIDRefs"];
        tell_others(node, "publicationEvent", &[&children[..], &attributes[..]].concat(), not_read);
        let text = |name: &'static str| children_named(node, name).next().and_then(text_of);
        let is_set = |name: &str| flag(attribute_of(node, name));
        children_named(node, "relatedPublicationEvent").for_each(|related| tell_others(related, "relatedPublicationEvent", &["publicationEventId"], not_read));
        PublicationEvent {
            event_id: attribute_of(node, "publicationEventId").unwrap_or_default(),
            name: attribute_of(node, "publicationEventName"),
            date: text("publicationDate").unwrap_or_default(),
            time: text("publicationTime"),
            duration: text("publicationDuration"),
            schedule_date: text("scheduleDate"),
            service: Outlet::from_xml(node, "publicationService", "serviceId", not_read),
            medium: Outlet::from_xml(node, "publicationMedium", "publicationMediumId", not_read),
            channel: Outlet::from_xml(node, "publicationChannel", "publicationChannelId", not_read),
            regions: regions_from_xml(&elements_at(node, &["publicationRegion"]), "publicationRegion", not_read),
            first_showing: is_set("firstShowing"),
            last_showing: is_set("lastShowing"),
            live: is_set("live"),
            live_production: is_set("liveProduction"),
            free: is_set("free"),
            note: attribute_of(node, "note"),
            format_id: attribute_of(node, "formatIdRef"),
            rights_ids: split_references(attribute_of(node, "rightsIDRefs")),
            related_event_ids: children_named(node, "relatedPublicationEvent").filter_map(|related| attribute_of(related, "publicationEventId")).collect(),
        }
    }
}

/// Gives the events in each element `parent` of `coreMetadata`.
pub(super) fn events_in<'node, 'input>(core: Node<'node, 'input>, parent: &str) -> Vec<Node<'node, 'input>> {
    core.children().filter(|child| is_ebucore(*child, parent)).flat_map(|parent| children_named(parent, "publicationEvent")).collect()
}

/// One publication that took place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Publication(pub PublicationEvent);

const OUTLET: &[Field] = &[descriptive("name"), descriptive("link"), descriptive("type").with(TERM)];
/// The fields of an event, planned or published. A published one is technical as a whole (`Publication::TIER`). The rights
/// that it names are a statement about rights: only their role sets them, and they go into no file.
pub(super) const EVENT: &[Field] = &[
    descriptive("event_id"), descriptive("name"), descriptive("date"), descriptive("time"), descriptive("duration"),
    descriptive("schedule_date"), descriptive("service").with(OUTLET), descriptive("medium").with(OUTLET),
    descriptive("channel").with(OUTLET), descriptive("regions").with(TERM), descriptive("first_showing"),
    descriptive("last_showing"), descriptive("live"), descriptive("live_production"), descriptive("free"),
    descriptive("note"), descriptive("format_id"), rights("rights_ids"), descriptive("related_event_ids"),
];

impl Entry for Publication {
    const NAME: &'static str = "publication_history";
    const TIER: Tier = Tier::Technical;
    const FIELDS: &'static [Field] = EVENT;
    const ELEMENTS: &'static [&'static str] = &["publicationHistory"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/publication_history/1.sql")];

    fn check(&self) -> Result<(), String> {
        self.0.check()
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        self.0.save(row, "published_event")
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Publication> {
        PublicationEvent::load(row, "published_event").map(Publication)
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        self.0.search_lines()
    }

    fn to_xml(&self) -> Element {
        self.0.to_xml()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Publication, String> {
        Ok(Publication(PublicationEvent::from_xml(node, not_read)))
    }

    fn place(core: &mut Element, element: Element) {
        core.child_named("ebucore:publicationHistory").push(element);
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        events_in(core, "publicationHistory")
    }
}

#[cfg(test)]
#[path = "publication_history_tests.rs"]
mod tests;
