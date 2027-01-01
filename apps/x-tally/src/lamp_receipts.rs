// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The receipts of the tally lamps (XTM (Ward-Beck XTM console) issue 451): a lamp that says what it shows is a
//! receiver of the tallies that it follows, and its answer is the strongest proof: `shown`.
//!
//! - Lamp device `n` is the receiver `lamp-<n>` of the owner `tally-lamps`. It follows `tally/lamp/<lamp>/colour`
//!   (a TALLY MASTER lamp), `tsl/<screen>/<index>/left` and `right` (a TSL (Television Systems Limited tally protocol)
//!   display) or `venue/<name>/state` (the ON AIR light of a venue).
//! - The state message of a lamp has `"changed_at"`: the time of the last change of its light, as text. The lamp
//!   answers in its health message with `"shown": "programme", "shown_changed_at": "<the same text>"`. Without
//!   `shown_changed_at`, only a report that came after the change counts.
//! - The first `shown` of a lamp sets `confirms: true` for it (saved). It can be set by hand, for a lamp that is dead
//!   from the start. A lamp that does not confirm is only `sent`: it is never shown as received.
//! - While the lamp shows the light that the Tap gave it, the Tap confirms each tally that the lamp follows with the
//!   value that the light was made from. A lamp that shows an older light confirms nothing: after the wait its
//!   tallies are not received.
//! - A lamp whose reports stopped (stale) is lost in the book: not received at once.
//! - `tally/device/<n>/receipt` is a tally for the control protocols: `sent`, `waiting`, `shown` or `not_received`.
//!
//! Why a separate file: lamps.rs lights the lamps; this file is what the receipts need of them. It is a part of
//! lamps.rs (`mod lamp_receipts` there), so that it reads the lamp table under the same lock.

use super::{lock, save, saved, shown_light, venue_of, Lamps, Light};
use crate::display::key_of;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use wbs_tally::receipts::{self, Proof, Receipt, Receiver};

/// The owner of the lamp receivers in the book.
pub(super) const OWNER: &str = "tally-lamps";
/// The time between two rounds of the receipts. Why: under the wait of 1 second, and not at each round of the lamps.
const ROUND_EVERY: Duration = Duration::from_millis(250);
/// The time between two declarations of the lamps, and between two reads of their states for the face.
const DECLARE_EVERY: Duration = Duration::from_secs(2);
const STATES_EVERY: Duration = Duration::from_secs(1);

/// What the receipts keep between rounds.
#[derive(Default)]
pub struct Round {
    looked: Option<Instant>,
    declared: Option<Instant>,
    /// Lamps were declared: an empty table must be declared one time more, so that they leave the book.
    declared_some: bool,
    states_read: Option<Instant>,
    /// The stale lamps that were marked as lost.
    lost: HashSet<usize>,
    /// The receipt tallies that were written, with their value.
    written: HashMap<usize, String>,
}

/// Gives the name of lamp device `number` as a receiver.
pub(super) fn receiver_name(number: usize) -> String {
    format!("lamp-{number}")
}

/// Gives the tallies that a lamp with the setting `follow` follows. Why: its receipts are for these tallies.
pub(super) fn paths_of(follow: &str) -> Vec<String> {
    if let Some(lamp) = follow.strip_prefix("lamp ") {
        return vec![format!("tally/lamp/{lamp}/colour")];
    }
    if let Some((screen, index)) = follow.strip_prefix("display ").and_then(key_of) {
        return vec![format!("tsl/{screen}/{index}/left"), format!("tsl/{screen}/{index}/right")];
    }
    venue_of(follow).map(|name| vec![format!("venue/{name}/state")]).unwrap_or_default()
}

/// Gives the lamps as receivers: one that confirms can say `shown`, another one is only `sent`.
pub(super) fn receivers(lamps: &Lamps) -> Vec<Receiver> {
    lamps.devices.iter().map(|(number, device)| Receiver { name: receiver_name(*number), label: device.name.clone(), can: if device.confirms { Proof::Shown } else { Proof::Sent }, paths: paths_of(&device.follow) }).collect()
}

/// Gives the light `light` to lamp `number`. A light that differs from the last one gets a new `changed_at`.
/// Why: the round of the lamps calls it for each lamp; the lamp answers with the same text.
pub(super) fn show(lamps: &mut Lamps, number: usize, light: Light) {
    if lamps.lights.insert(number, light) != Some(light) {
        lamps.changed.insert(number, (wbs_tally::tai(wbs_common::now_seconds()), Instant::now()));
    }
}

/// Gives the `changed_at` text of lamp `number` ("" before its first change).
pub(super) fn changed_at(lamps: &Lamps, number: usize) -> &str {
    lamps.changed.get(&number).map_or("", |(text, _)| text.as_str())
}

/// Takes `shown` and `shown_changed_at` of a health report of lamp `number`. The first `shown` of a lamp makes it a
/// lamp that confirms.
pub(super) fn take_shown(lamps: &mut Lamps, number: usize, report: &Map<String, Value>, now: Instant) {
    let Some(shown) = report.get("shown").and_then(Value::as_str) else { return };
    let health = lamps.health.entry(number).or_default();
    health.shown = Some((shown.chars().take(24).collect(), report.get("shown_changed_at").and_then(Value::as_str).map(|text| text.chars().take(48).collect()), now));
    if let Some(device) = lamps.devices.get_mut(&number).filter(|device| !device.confirms) {
        device.confirms = true;
        lamps.unsaved = true;
    }
}

/// Reads `confirms` of a lamp setting (`before` when it is not given).
pub(super) fn confirms_of(body: &Map<String, Value>, before: bool) -> Result<bool, String> {
    body.get("confirms").map_or(Ok(before), |confirms| confirms.as_bool().ok_or_else(|| "confirms is true or false".to_string()))
}

/// Tells if lamp `number` says that it shows the light that the Tap gave it last: the same state, and the same
/// `changed_at`, or (when the lamp gives none) a report that came after the change.
pub(super) fn shows_its_light(lamps: &Lamps, number: usize) -> bool {
    let Some((shown, shown_changed_at, heard)) = lamps.health.get(&number).and_then(|health| health.shown.as_ref()) else { return false };
    // while a TEST or the WALK lies over the light, the lamp shows the test: with the right `changed_at` it took the change
    let light = shown_light(lamps, number);
    let current = match (shown_changed_at, lamps.changed.get(&number)) {
        (Some(text), _) => text == changed_at(lamps, number),
        (None, Some((_, changed))) => heard > changed,
        (None, None) => true,
    };
    shown == light.state.name() && current
}

/// Gives the word of the receipt of each lamp from a report of the book (`receipts::receipts`): `not_received`
/// when one of its tallies is, else `waiting`, else `shown`; `sent` for a lamp that cannot answer.
pub(super) fn states_of(report: &Value) -> HashMap<usize, String> {
    let mut states: HashMap<usize, &str> = HashMap::new();
    let rank = |state: &str| ["sent", "shown", "waiting", "not_received"].iter().position(|word| *word == state).unwrap_or(0);
    for receiver in report["tallies"].as_array().into_iter().flatten().flat_map(|tally| tally["receivers"].as_array().into_iter().flatten()) {
        let Some(number) = receiver["name"].as_str().and_then(|name| name.strip_prefix("lamp-")).and_then(|number| number.parse::<usize>().ok()) else { continue };
        let state = match receiver["state"].as_str() {
            Some("received") => "shown",
            Some("waiting") => "waiting",
            Some("not_received") => "not_received",
            _ => "sent",
        };
        let worst = states.entry(number).or_insert(state);
        if rank(state) > rank(worst) {
            *worst = state;
        }
    }
    states.into_iter().map(|(number, state)| (number, state.to_string())).collect()
}

/// What one round reads from the lamp table, under its lock.
struct Seen {
    receivers: Vec<Receiver>,
    /// The lamps that show their light now, with the tallies that they follow.
    showing: Vec<(usize, Vec<String>)>,
    /// The lamps that confirm and whose reports stopped.
    stale: HashSet<usize>,
    /// The saved settings, when a lamp became one that confirms.
    to_save: Option<String>,
}

/// Reads the lamp table for one round.
fn seen(now: Instant) -> Seen {
    let mut lamps = lock();
    let confirming: Vec<usize> = lamps.devices.iter().filter(|(_, device)| device.confirms).map(|(number, _)| *number).collect();
    let showing = confirming.iter().filter(|number| shows_its_light(&lamps, **number) && !lamps.stale(**number, now)).map(|number| (*number, paths_of(&lamps.devices[number].follow))).collect();
    let stale = confirming.iter().copied().filter(|number| lamps.stale(*number, now)).collect();
    let to_save = std::mem::take(&mut lamps.unsaved).then(|| saved(&lamps).to_string());
    Seen { receivers: receivers(&lamps), showing, stale, to_save }
}

/// Gives the receipts of the lamps that show their light: for each tally that such a lamp follows, the value that
/// the tally has now.
fn receipts_of(showing: &[(usize, Vec<String>)]) -> Vec<Receipt> {
    let prefixes: HashSet<&str> = showing.iter().flat_map(|(_, paths)| paths.iter()).filter_map(|path| path.split_inclusive('/').next()).collect();
    let values: HashMap<String, Value> = prefixes.into_iter().flat_map(wbs_tally::values_under).collect();
    showing
        .iter()
        .flat_map(|(number, paths)| paths.iter().map(move |path| (number, path)))
        .filter_map(|(number, path)| Some(Receipt { path: path.clone(), receiver: receiver_name(*number), value: values.get(path)?.clone(), origin_timestamp: None, proof: Proof::Shown }))
        .collect()
}

/// One round of the receipts, at most each `ROUND_EVERY`: declares the lamps, confirms for those that show their
/// light, marks the stale ones as lost, and reads the state of each lamp for the face and its tally.
///
/// Why: the round of the lamps (`tick`) calls it after it gave each lamp its light.
pub(super) fn round(round: &mut Round, now: Instant) {
    if round.looked.is_some_and(|looked| now.saturating_duration_since(looked) < ROUND_EVERY) {
        return;
    }
    round.looked = Some(now);
    let seen = seen(now);
    if let Some(text) = &seen.to_save {
        save(text);
    }
    if seen.receivers.is_empty() && !round.declared_some {
        return;
    }
    if round.declared.is_none_or(|declared| now.saturating_duration_since(declared) >= DECLARE_EVERY) {
        round.declared = Some(now);
        round.declared_some = !seen.receivers.is_empty();
        receipts::set_receivers(OWNER, &seen.receivers);
    }
    let answers = receipts_of(&seen.showing);
    if !answers.is_empty() {
        receipts::confirm_many(&answers);
    }
    for number in &seen.stale {
        if round.lost.insert(*number) {
            receipts::lost(&receiver_name(*number));
        }
    }
    round.lost.retain(|number| seen.stale.contains(number));
    if round.states_read.is_none_or(|read| now.saturating_duration_since(read) >= STATES_EVERY) {
        round.states_read = Some(now);
        write_states(round, states_of(&receipts::receipts(None)));
    }
}

/// Keeps the receipt word of each lamp for the face, and writes the tallies `tally/device/<n>/receipt` that changed.
fn write_states(round: &mut Round, states: HashMap<usize, String>) {
    let names: HashMap<usize, String> = {
        let mut lamps = lock();
        lamps.receipts = states.clone();
        lamps.devices.iter().map(|(number, device)| (*number, device.name.clone())).collect()
    };
    round.written.retain(|number, _| names.contains_key(number));
    for (number, name) in names {
        let state = states.get(&number).cloned().unwrap_or_else(|| "sent".to_string());
        if round.written.get(&number) != Some(&state) {
            wbs_tally::set(&format!("tally/device/{number}/receipt"), &format!("{name} · RECEIPT"), "TALLY", json!(state), "tap");
            round.written.insert(number, state);
        }
    }
}
