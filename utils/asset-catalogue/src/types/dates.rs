// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Dates: the EBUCore element `date` (EBU (European Broadcasting Union) Tech 3293 §3.15,
//! WardBeckSystems/WBSps.ca-Site-building-tools#176).
//!
//! ```json
//! {"kind": "created", "dates": {"date": "2026-12-30", "time": "20:15:00-05:00"}}
//! {"kind": "issued", "dates": {"date": "2026-12-31", "time": "01:00:00-05:00"}, "broadcast_day": "2026-12-30"}
//! ```
//!
//! - A time has its zone. Without one nobody can say when it was.
//! - A schedule runs past midnight: an item at 1 a.m. is on the next day of the clock and still on the broadcast day before.
//!   `broadcast_day` keeps that day apart from the clock. A person or a schedule declares it; it is never worked out from
//!   the time, because each station starts its day at another hour.
//! - The element `date` of EBUCore has no place for the broadcast day (only a publication event has: `scheduleDate`, #187).
//!   So it is written beside its date, in the same element, as an alternative date with the type "Broadcast day".

use crate::entry::{Entry, EntryRow, FileFacts, Tier};
use crate::error::Result as CatalogueResult;
use crate::fields::{descriptive, Field, DATES, TERM};
use crate::shared::{check_optional, is_date, is_time, Dates, LanguageText, Term};
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use crate::{Error, Store};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The kinds of date: the elements inside `date`, in the order of the schema.
const KINDS: [&str; 13] = ["created", "issued", "modified", "digitised", "released", "copyrighted", "encoded", ALTERNATIVE, "ingested", "archived", "deleted", "produced", "planned"];
/// A date of another kind. Its type says which.
const ALTERNATIVE: &str = "alternative";
/// The type of the alternative date that is the broadcast day of the date beside it.
const BROADCAST_DAY: &str = "Broadcast day";

/// Where the day is in the chunk `bext` (EBU Tech 3285): OriginationDate.
const ORIGINATION_DATE: std::ops::Range<usize> = 320..330;

/// One date of the asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetDate {
    /// One of `KINDS`.
    pub kind: String,
    /// Which date an `alternative` one is.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub date_type: Option<Term>,
    pub dates: Dates,
    /// The day of the schedule that the date belongs to: `2026-12-30`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast_day: Option<String>,
    /// How exact the date is: `about`, `month`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Tells whether a time names its zone: `01:00:00Z`, `01:00:00-05:00`.
fn has_zone(time: &str) -> bool {
    time.ends_with('Z') || time.contains(['+', '-'])
}

/// Gives the number of a day that `is_date` has accepted: the next day has the next number.
fn day_number(day: &str) -> i64 {
    let part = |range: std::ops::Range<usize>| day[range].parse::<i64>().unwrap_or_default();
    let (year, month) = (part(0..4), part(5..7));
    // The year starts in March here, so that the leap day is its last day.
    let (year, month) = if month < 3 { (year - 1, month + 9) } else { (year, month - 3) };
    365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + part(8..10)
}

/// Gives the dates inside an element `date`, and the broadcast day of its one date. With more dates than one nobody can
/// say to which of them the broadcast day belongs: it is then a date by itself.
fn dates_in<'node, 'input>(parent: Node<'node, 'input>) -> (Vec<Node<'node, 'input>>, Option<String>) {
    let all: Vec<_> = parent.children().filter(|child| child.is_element() && KINDS.contains(&child.tag_name().name())).collect();
    let is_day = |node: &Node| node.tag_name().name() == ALTERNATIVE && attribute_of(*node, "typeLabel").is_some_and(|label| label.eq_ignore_ascii_case(BROADCAST_DAY));
    let (days, others): (Vec<_>, Vec<_>) = all.iter().copied().partition(is_day);
    match (&days[..], others.len()) {
        ([day], 1) if attribute_of(*day, "date").is_some() => (others, attribute_of(*day, "date")),
        _ => (all, None),
    }
}

/// Takes the times without a zone out of `dates`, and tells it. The day stays: it is still true.
fn without_vague_times(dates: Dates, kind: &str, not_read: &mut Vec<String>) -> Dates {
    let mut keep = |time: Option<String>| {
        let kept = time.clone().filter(|time| has_zone(time));
        if kept != time {
            not_read.push(format!("date: not kept: the time of {kind}, because it has no zone"));
        }
        kept
    };
    Dates { time: keep(dates.time), start_time: keep(dates.start_time), end_time: keep(dates.end_time), ..dates }
}

impl AssetDate {
    /// Checks that the broadcast day is a day beside the date. The day of the clock can be one off either way: the date may
    /// be in the zone of another place.
    fn check_broadcast_day(&self) -> Result<(), String> {
        let Some(day) = &self.broadcast_day else { return Ok(()) };
        if !is_date(day) || day.len() != 10 {
            return Err(format!("broadcast_day {day:?} is not in the form 2026-12-30"));
        }
        let date = self.dates.date.as_ref().or(self.dates.start_date.as_ref()).ok_or("a broadcast day needs its date")?;
        if (day_number(day) - day_number(date)).abs() > 1 {
            return Err(format!("the broadcast day {day} is more than one day from the date {date}"));
        }
        Ok(())
    }
}

impl Entry for AssetDate {
    const NAME: &'static str = "dates";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("type").with(TERM), descriptive("dates").with(DATES), descriptive("broadcast_day"),
        descriptive("precision"), descriptive("note"),
    ];
    const ELEMENTS: &'static [&'static str] = &["date"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/dates/1.sql")];

    fn check(&self) -> Result<(), String> {
        if !KINDS.contains(&self.kind.as_str()) {
            return Err(format!("kind is one of {}", KINDS.join(", ")));
        }
        if (self.kind == ALTERNATIVE) != self.date_type.is_some() {
            return Err("an alternative date needs its type, and no other date has one".into());
        }
        Term::check("the type", &self.date_type)?;
        Dates::check("the date", &Some(self.dates.clone()))?;
        if let Some(time) = [&self.dates.time, &self.dates.start_time, &self.dates.end_time].into_iter().flatten().find(|time| !has_zone(time)) {
            return Err(format!("the time {time} needs its zone, as in {time}-05:00 or {time}Z"));
        }
        self.check_broadcast_day()?;
        check_optional("the precision", &self.precision)?;
        check_optional("the note", &self.note)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO asset_date VALUES (?1, ?2, ?3, ?4, ?5)", (row.entry, &self.kind, &self.broadcast_day, &self.precision, &self.note))?;
        row.save_term("type", &self.date_type)?;
        row.save_dates("dates", &Some(self.dates.clone()))
    }

    fn load(row: &EntryRow) -> rusqlite::Result<AssetDate> {
        let (date_type, dates) = (row.load_term("type")?, row.load_dates("dates")?.unwrap_or_default());
        row.connection.query_row("SELECT kind, broadcast_day, precision, note FROM asset_date WHERE entry_id = ?1", [row.entry], |columns| {
            Ok(AssetDate { kind: columns.get(0)?, date_type, dates, broadcast_day: columns.get(1)?, precision: columns.get(2)?, note: columns.get(3)? })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let dates = &self.dates;
        let texts = [&dates.year, &dates.date, &dates.start_year, &dates.start_date, &dates.period, &self.broadcast_day, &self.note];
        texts.into_iter().flatten().map(|text| LanguageText::plain(text)).chain(Term::search_line(&self.date_type)).collect()
    }

    fn to_xml(&self) -> Element {
        let date = Dates::to_xml(&Some(self.dates.clone()), Term::to_xml(&self.date_type, "type", Element::new(&format!("ebucore:{}", self.kind))));
        let day = self.broadcast_day.as_ref().map(|day| Element::new("ebucore:alternative").attribute("typeLabel", Some(BROADCAST_DAY)).attribute("date", Some(day)));
        // The schema has an order: the kinds after `alternative` stand behind it.
        let after = KINDS.iter().skip_while(|kind| **kind != ALTERNATIVE).skip(1).any(|kind| *kind == self.kind);
        let (first, second) = if after { (day, Some(date)) } else { (Some(date), day) };
        let note = self.note.as_ref().map(|note| Element::new("ebucore:note").text(note));
        [first, second, note].into_iter().flatten().fold(Element::new("ebucore:date").attribute("precision", self.precision.as_ref()), Element::child)
    }

    /// Gives when the recorder started. A take of SPROCKETS says the moment with the zone of its clock (`capture_start`): the day
    /// and the time with the zone are kept. Another file has the day in the chunk `bext`; its time is not kept, because that
    /// chunk names no zone.
    fn from_file(facts: &FileFacts) -> Option<AssetDate> {
        let created = |date: String, time: Option<String>| AssetDate { kind: "created".into(), date_type: None, dates: Dates { date: Some(date), time, ..Dates::default() }, broadcast_day: None, precision: None, note: None };
        let moment = facts.capture_start.and_then(|moment| moment.split_once('T')).filter(|(date, time)| is_date(date) && is_time(time) && has_zone(time));
        if let Some((date, time)) = moment {
            return Some(created(date.into(), Some(time.into())));
        }
        let day = std::str::from_utf8(facts.broadcast.get(ORIGINATION_DATE)?).ok()?;
        // Some recorders write another sign between the numbers, which the standard allows.
        let day: String = day.chars().map(|character| if character.is_ascii_digit() { character } else { '-' }).collect();
        is_date(&day).then(|| created(day, None))
    }

    /// Gives each date in each element `date`, or the element itself when it has none that can be read.
    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        let parents: Vec<Node<'node, 'input>> = core.children().filter(|child| crate::xml::is_ebucore(*child, "date")).collect();
        parents.into_iter().flat_map(|parent| Some(dates_in(parent).0).filter(|dates| !dates.is_empty()).unwrap_or(vec![parent])).collect()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<AssetDate, String> {
        let kind = node.tag_name().name();
        let parent = node.parent().filter(|_| kind != "date").ok_or("a date that does not say what happened then")?;
        let (dates, broadcast_day) = dates_in(parent);
        // The precision and the note are of the whole element: they are kept when it has one date.
        let alone = dates.len() == 1;
        if dates.first() == Some(&node) {
            let kept: Vec<&str> = KINDS.into_iter().chain(["note", "precision"].into_iter().filter(|_| alone)).collect();
            tell_others(parent, "date", &kept, not_read);
        }
        Ok(AssetDate {
            kind: kind.into(),
            date_type: Term::from_xml(node, "type"),
            dates: without_vague_times(Dates::from_xml(node).unwrap_or_default(), kind, not_read),
            broadcast_day,
            precision: attribute_of(parent, "precision").filter(|_| alone),
            note: children_named(parent, "note").next().and_then(text_of).filter(|_| alone),
        })
    }
}

impl Store {
    /// Gives the dates of all assets on one broadcast day, in the order in which they happen:
    /// `[{uuid, entry_id, kind, broadcast_day, date, time}]`. An item with no declared broadcast day is on the day of its
    /// date. An item with no time comes first in its day.
    pub fn broadcast_day(&self, day: &str) -> CatalogueResult<Value> {
        if !is_date(day) || day.len() != 10 {
            return Err(Error::Refused("broadcast_day is a day in the form 2026-12-30".into()));
        }
        let connection = self.connection();
        // julianday brings each time from its zone to one clock, so that items of two zones sort right.
        let mut statement = connection.prepare(
            "WITH item AS (
                 SELECT asset_uuid, entry_id, position, kind, broadcast_day, coalesce(date, start_date) AS day, iif(date IS NULL, start_time, time) AS time
                 FROM asset_date JOIN entry USING (entry_id) JOIN entry_dates USING (entry_id) WHERE field = 'dates'
             )
             SELECT asset_uuid, entry_id, kind, day, time FROM item WHERE coalesce(broadcast_day, substr(day, 1, 10)) = ?1
             ORDER BY time IS NOT NULL, julianday(substr(day, 1, 10) || coalesce('T' || time, '')), asset_uuid, position",
        )?;
        let rows = statement.query_map([day], |row| {
            Ok(json!({"uuid": row.get::<_, String>(0)?, "entry_id": row.get::<_, i64>(1)?, "kind": row.get::<_, String>(2)?, "broadcast_day": day, "date": row.get::<_, String>(3)?, "time": row.get::<_, Option<String>>(4)?}))
        })?;
        Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
    }
}

#[cfg(test)]
#[path = "dates_tests.rs"]
mod tests;
