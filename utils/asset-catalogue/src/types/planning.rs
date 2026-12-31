// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Planning: what is planned to be published. It is the EBUCore element `planning` (EBU (European Broadcasting Union) Tech
//! 3293 §3.15, WardBeckSystems/WBSps.ca-Site-building-tools#188).
//!
//! A plan stays as it was made, apart from what happened (#187). `Store::reconcile` puts the two beside each other:
//!
//! 1. A publication that names the planned event (or is named by it) belongs to it.
//! 2. Of the others, the nearest in time do, when they are on the same channel, in the same day of the schedule, and no
//!    further apart than the caller allows.
//!
//! Times are compared as moments, so midnight and the time zones make no difference. A time with a zone and one without
//! are not compared: nobody declared how far apart they are.
//!
//! The rundown (#166) and the music log (#167) are to write their items here.

use super::publication_history::{EVENT, events_in, number_of_day, seconds_of_duration, Outlet, Publication, PublicationEvent, SECONDS_IN_A_DAY};
use crate::entry::{Entry, EntryRow, Tier};
use crate::error::Result as StoreResult;
use crate::fields::Field;
use crate::shared::LanguageText;
use crate::store::{data_type_of, role_of, uuid_of, values, Store};
use crate::xml::Element;
use roxmltree::Node;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One publication that is planned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlannedEvent(pub PublicationEvent);

impl Entry for PlannedEvent {
    const NAME: &'static str = "planning";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = EVENT;
    const ELEMENTS: &'static [&'static str] = &["planning"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/planning/1.sql")];

    fn check(&self) -> Result<(), String> {
        self.0.check()
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        self.0.save(row, "planned_event")
    }

    fn load(row: &EntryRow) -> rusqlite::Result<PlannedEvent> {
        PublicationEvent::load(row, "planned_event").map(PlannedEvent)
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        self.0.search_lines()
    }

    fn to_xml(&self) -> Element {
        self.0.to_xml()
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<PlannedEvent, String> {
        Ok(PlannedEvent(PublicationEvent::from_xml(node, not_read)))
    }

    fn place(core: &mut Element, element: Element) {
        core.child_named("ebucore:planning").push(element);
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        events_in(core, "planning")
    }
}

// ── the plan beside what happened ────────────────────────────────────────────────────────────────────────────────────

/// How a publication was found for a planned event.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedBy {
    Identifier,
    Time,
}

/// One planned event and what came of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reconciled {
    pub planned: String,
    /// The publication. None: there is none in the history. That does not say why.
    pub as_run: Option<String>,
    pub matched_by: Option<MatchedBy>,
    /// How much later than planned it started; under 0 when it was earlier. None: one of the two has no time, or no zone.
    pub late_seconds: Option<f64>,
    /// How much longer than planned it was. None: one of the two has no duration.
    pub longer_seconds: Option<f64>,
}

/// The plan of an asset beside its history.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reconciliation {
    pub planned: Vec<Reconciled>,
    /// Publications that no planned event has.
    pub not_planned: Vec<String>,
}

/// A moment: seconds from a fixed one, and whether its time zone is known. Two moments compare only when both are, or when
/// both are not.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Moment {
    seconds: f64,
    has_zone: bool,
}

/// Tells whether two outlets are the same: by their links when both have one, and else by their names. None: they have
/// nothing in common by which to tell.
fn is_same_outlet(one: &Outlet, other: &Outlet) -> Option<bool> {
    match (&one.link, &other.link, &one.name, &other.name) {
        (Some(link), Some(other), _, _) => Some(link == other),
        (_, _, Some(name), Some(other)) => Some(name.to_lowercase() == other.to_lowercase()),
        _ => None,
    }
}

/// Gives when the event starts. None: it has no time.
fn starts_at(event: &PublicationEvent) -> Option<Moment> {
    let time = event.time.as_ref()?;
    let (clock, zone) = match time.strip_suffix('Z') {
        Some(clock) => (clock, Some(0.0)),
        None => match time.rfind(['+', '-']) {
            Some(at) => (&time[..at], Some(seconds_of_clock(&time[at + 1..])? * if time[at..].starts_with('-') { -1.0 } else { 1.0 })),
            None => (time.as_str(), None),
        },
    };
    let seconds = number_of_day(&event.date)? as f64 * SECONDS_IN_A_DAY + seconds_of_clock(clock)? - zone.unwrap_or(0.0);
    Some(Moment { seconds, has_zone: zone.is_some() })
}

/// Tells whether two events are on the same channel, or on the same service when a channel is not known for both.
fn is_at_same_outlet(planned: &PublicationEvent, as_run: &PublicationEvent) -> bool {
    let compare = |one: &Option<Outlet>, other: &Option<Outlet>| one.as_ref().zip(other.as_ref()).and_then(|(one, other)| is_same_outlet(one, other));
    compare(&planned.channel, &as_run.channel).or_else(|| compare(&planned.service, &as_run.service)).unwrap_or(false)
}

/// Gives the seconds of `23:15:00.250`, or of the zone `05:00`.
fn seconds_of_clock(clock: &str) -> Option<f64> {
    clock.split(':').zip([3600.0, 60.0, 1.0]).try_fold(0.0, |seconds, (part, length)| Some(seconds + part.parse::<f64>().ok()? * length))
}

/// Gives how many seconds later than planned the publication started. None: the two cannot be compared.
fn lateness(planned: &PublicationEvent, as_run: &PublicationEvent) -> Option<f64> {
    let (planned, as_run) = (starts_at(planned)?, starts_at(as_run)?);
    // To the millisecond: a number of seconds this large is not exact below that.
    (planned.has_zone == as_run.has_zone).then(|| ((as_run.seconds - planned.seconds) * 1000.0).round() / 1000.0)
}

/// Tells whether the times may say that the two are one: the same place, and not two days of the schedule.
fn can_be_one(planned: &PublicationEvent, as_run: &PublicationEvent) -> bool {
    let is_other_day = planned.schedule_date.as_ref().zip(as_run.schedule_date.as_ref()).is_some_and(|(planned, as_run)| planned != as_run);
    is_at_same_outlet(planned, as_run) && !is_other_day
}

/// Puts the plan beside the history. `tolerance`: the most seconds between two that only their times bring together.
pub fn reconcile(planned: &[PublicationEvent], as_run: &[PublicationEvent], tolerance: f64) -> Reconciliation {
    // For each planned event: the place of its publication, and how it was found.
    let mut found: Vec<Option<(usize, MatchedBy)>> = vec![None; planned.len()];
    let mut is_taken = vec![false; as_run.len()];
    let mut join = |plan: usize, run: usize, by: MatchedBy| {
        if found[plan].is_none() && !is_taken[run] {
            (found[plan], is_taken[run]) = (Some((run, by)), true);
        }
    };
    let pairs = || (0..planned.len()).flat_map(|plan| (0..as_run.len()).map(move |run| (plan, run)));
    for (plan, run) in pairs() {
        if as_run[run].related_event_ids.contains(&planned[plan].event_id) || planned[plan].related_event_ids.contains(&as_run[run].event_id) {
            join(plan, run, MatchedBy::Identifier);
        }
    }
    let distance = |(plan, run): (usize, usize)| lateness(&planned[plan], &as_run[run]).map(f64::abs).filter(|distance| *distance <= tolerance && can_be_one(&planned[plan], &as_run[run])).map(|distance| (distance, plan, run));
    let mut near: Vec<(f64, usize, usize)> = pairs().filter_map(distance).collect();
    // The nearest first. Two that are as near keep the order of the plan.
    near.sort_by(|one, other| one.0.total_cmp(&other.0));
    for (_, plan, run) in near {
        join(plan, run, MatchedBy::Time);
    }
    let seconds = |event: &PublicationEvent| event.duration.as_deref().and_then(seconds_of_duration);
    let result = planned.iter().zip(&found).map(|(plan, found)| {
        let run = found.map(|(run, _)| &as_run[run]);
        Reconciled {
            planned: plan.event_id.clone(),
            as_run: run.map(|run| run.event_id.clone()),
            matched_by: found.map(|(_, by)| by),
            late_seconds: run.and_then(|run| lateness(plan, run)),
            longer_seconds: run.and_then(|run| Some(seconds(run)? - seconds(plan)?)),
        }
    });
    let not_planned = as_run.iter().zip(&is_taken).filter(|(_, is_taken)| !**is_taken).map(|(run, _)| run.event_id.clone()).collect();
    Reconciliation { planned: result.collect(), not_planned }
}

/// Gives the events of one data type of the asset.
fn events(transaction: &Transaction, uuid: &str, data_type: &str) -> StoreResult<Vec<PublicationEvent>> {
    Ok(values(transaction, uuid, data_type_of(data_type)?)?.into_iter().filter_map(|kept| PublicationEvent::deserialize(&kept.value).ok()).collect())
}

impl Store {
    /// Puts the plan of the asset beside what was published. `tolerance`: the most seconds between a planned event and a
    /// publication that does not name it.
    pub fn reconcile(&self, uuid: &str, tolerance: f64) -> StoreResult<Value> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            role_of(transaction, &uuid)?;
            Ok(json!(reconcile(&events(transaction, &uuid, PlannedEvent::NAME)?, &events(transaction, &uuid, Publication::NAME)?, tolerance)))
        })
    }
}

#[cfg(test)]
#[path = "planning_tests.rs"]
mod tests;
