// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shows: each declared show, its venue and its on-air state, kept in the Tap (XTM (Ward-Beck XTM console) #399).
//!
//! Why: every window, LOGIC and every control protocol must see the same answer to "is this show on air". Before, one
//! browser kept the answer, so the Tap could not light an ON AIR light. The state is a state only: it refuses no
//! route and no recall (XTM #320, there is no LOCK).
//!
//! A show has one of three states: OFF AIR, REHEARSE, ON AIR. The console state is the strictest state of all shows.
//! At most `ON_AIR_LIMIT` shows are ON AIR at once. A show that is not OFF AIR holds a block of console banks.
//!
//! Files of the crate:
//! - lib.rs (this file): the shows, the rules and the API (Application Programming Interface).
//! - venues.rs: the state of each venue, from its shows (XTM #450).
//! - store.rs: the two files beside the log.
//! - plugin.rs: the plugin that connects the crate to the Tap host, and the parameters.
//!
//! API:
//! - GET  /api/shows: {revision, known, console, limit, shows, ended, states, names, venues, venue_states}
//! - POST /api/shows: {action: "declare", id, label, sport, venue, banks} | {action: "state", slot or id, state}
//!   | {action: "end", id}. The answer is the new GET.

mod plugin;
mod store;
pub mod venues;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// How many shows can be declared at once. Why: each has a bucket of its own in the console (XTM src/core/shows.ts).
pub const SLOTS: usize = 24;
/// How many shows can be ON AIR at once (user, 2026-12-25: "actually 2 at a time for now").
pub const ON_AIR_LIMIT: usize = 2;
/// The banks of eight channels of the console (128 channels). Why: a block of banks must end inside the console.
pub const CONSOLE_BANKS: u32 = 16;
/// The banks a show takes when it does not say. Why: a placement fills 24 channels.
const BANKS_USUAL: u32 = 3;
/// The most ids kept in the list of ended shows. Why: the list must not grow with no end.
const ENDED_MAXIMUM: usize = 64;
/// The words that the limit gives. Why: the console shows these words to the operator.
const LIMIT_WORDS: &str = "2 SHOWS ARE ON AIR, THE MOST THERE CAN BE: TAKE ONE OFF THE AIR FIRST";

/// The on-air state of a show, of a venue or of the console. The order is the strictness: ON AIR is the strictest.
///
/// Why: the console and a venue show the strictest state of their shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum OnAirState {
    #[default]
    OffAir,
    Rehearse,
    OnAir,
}

impl OnAirState {
    /// Gives the state as the word of the API and of the parameters.
    pub fn word(self) -> &'static str {
        match self {
            OnAirState::OffAir => "off_air",
            OnAirState::Rehearse => "rehearse",
            OnAirState::OnAir => "on_air",
        }
    }
    /// Reads a word of the API. Why: a POST, a parameter and the state file give the state as a word.
    pub fn parse(word: &str) -> Option<OnAirState> {
        match word {
            "off_air" => Some(OnAirState::OffAir),
            "rehearse" => Some(OnAirState::Rehearse),
            "on_air" => Some(OnAirState::OnAir),
            _ => None,
        }
    }
}

/// One declared show.
#[derive(Clone, Debug, PartialEq)]
pub struct Show {
    /// Its bucket in the console, 1 to `SLOTS`.
    pub slot: usize,
    /// Its id, as the console made it ("arena:hockey").
    pub id: String,
    /// The name of its menu item ("HOCKEY").
    pub label: String,
    pub sport: String,
    pub venue: String,
    /// How many console banks it needs.
    pub banks: u32,
    /// The first bank of its block (0: channels 1 to 8). None: no block was free. An OFF AIR show keeps the block it
    /// had last, and takes it again when it is free.
    pub first_bank: Option<u32>,
    pub state: OnAirState,
    /// When the state last changed, in milliseconds since 1970.
    pub since: u64,
}

/// Every show, and what the pages need to join in.
///
/// Why: the rules work on this value with no file and no lock, so that the tests can check them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shows {
    pub shows: Vec<Show>,
    /// The ids of the shows that were ended here. Why: a page that still has such a show drops it.
    pub ended: Vec<String>,
    /// It increases with each change. Why: a page applies an answer only when it is new.
    pub revision: u64,
    /// True when a show was declared here at some time. Why: only the first page declares its own shows.
    pub known: bool,
}

/// Reads a text field of a request: trimmed, with a longest length.
fn text_field(request: &Map<String, Value>, key: &str, longest: usize) -> Option<String> {
    request.get(key).and_then(Value::as_str).map(|text| text.trim().chars().take(longest).collect())
}

impl Shows {
    /// Gives the strictest state of all shows. Why: the console shows ON AIR while any show is ON AIR.
    pub fn console(&self) -> OnAirState {
        self.shows.iter().map(|show| show.state).max().unwrap_or_default()
    }

    /// Gives the position of the show that a request names with `slot` or `id`.
    fn position_of(&self, request: &Map<String, Value>) -> Result<usize, String> {
        if let Some(slot) = request.get("slot").and_then(Value::as_u64) {
            return self.shows.iter().position(|show| show.slot as u64 == slot).ok_or(format!("no show in slot {slot}"));
        }
        let id = request.get("id").and_then(Value::as_str).ok_or("give the slot or the id of the show")?;
        self.shows.iter().position(|show| show.id == id).ok_or(format!("no show {id}"))
    }

    /// Gives the show at `position` a block of banks that no other show holds: the one it had, else the lowest free
    /// one, else none.
    ///
    /// Why: two shows that are not OFF AIR must not share a channel strip.
    fn take_block(&mut self, position: usize) {
        let banks = self.shows[position].banks;
        let held: Vec<(u32, u32)> = self
            .shows
            .iter()
            .enumerate()
            .filter(|(other, show)| *other != position && show.state != OnAirState::OffAir)
            .filter_map(|(_, show)| show.first_bank.map(|first| (first, show.banks)))
            .collect();
        let free = |first: u32| first + banks <= CONSOLE_BANKS && held.iter().all(|(other_first, other_banks)| first + banks <= *other_first || first >= other_first + other_banks);
        let had = self.shows[position].first_bank.filter(|first| free(*first));
        self.shows[position].first_bank = had.or_else(|| (0..CONSOLE_BANKS).find(|first| free(*first)));
    }

    /// Declares a show, or updates the one with the same id. A new show takes the lowest free slot and is OFF AIR.
    ///
    /// Why: a page declares each show that the operator makes, so that the Tap knows its name and its venue.
    pub fn declare(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let id = text_field(request, "id", 80).filter(|id| !id.is_empty()).ok_or("declare needs an id")?;
        let banks = match request.get("banks").filter(|value| !value.is_null()) {
            Some(value) => Some(value.as_u64().filter(|banks| (1..=CONSOLE_BANKS as u64).contains(banks)).ok_or(format!("banks: 1 … {CONSOLE_BANKS}"))? as u32),
            None => None,
        };
        let position = match self.shows.iter().position(|show| show.id == id) {
            Some(position) => position,
            None => {
                let slot = (1..=SLOTS).find(|slot| self.shows.iter().all(|show| show.slot != *slot)).ok_or("END A SHOW FIRST")?;
                self.shows.push(Show { slot, id: id.clone(), label: String::new(), sport: String::new(), venue: String::new(), banks: BANKS_USUAL, first_bank: None, state: OnAirState::OffAir, since: 0 });
                self.shows.len() - 1
            }
        };
        let show = &mut self.shows[position];
        if let Some(label) = text_field(request, "label", 60) {
            show.label = label;
        }
        if let Some(sport) = text_field(request, "sport", 40) {
            show.sport = sport;
        }
        if let Some(venue) = text_field(request, "venue", 40) {
            show.venue = venue;
        }
        if let Some(banks) = banks {
            show.banks = banks;
        }
        if show.state != OnAirState::OffAir {
            self.take_block(position);
        }
        self.ended.retain(|ended| *ended != id);
        self.known = true;
        self.revision += 1;
        Ok(())
    }

    /// Sets the state of one show. Only a third show ON AIR is refused. Leaving OFF AIR takes a block of banks.
    ///
    /// Why: the three keys of a show, LOGIC and every control protocol set the state with this one rule.
    pub fn set_state(&mut self, request: &Map<String, Value>, now_milliseconds: u64) -> Result<(), String> {
        let position = self.position_of(request)?;
        let word = request.get("state").and_then(Value::as_str).unwrap_or_default();
        let state = OnAirState::parse(word).ok_or("state: off_air, rehearse or on_air")?;
        let before = self.shows[position].state;
        if state == before {
            return Ok(());
        }
        let on_air_others = self.shows.iter().enumerate().filter(|(other, show)| *other != position && show.state == OnAirState::OnAir).count();
        if state == OnAirState::OnAir && on_air_others >= ON_AIR_LIMIT {
            return Err(LIMIT_WORDS.into());
        }
        self.shows[position].state = state;
        self.shows[position].since = now_milliseconds;
        if before == OnAirState::OffAir {
            self.take_block(position);
        }
        self.revision += 1;
        Ok(())
    }

    /// Ends a show: its slot is free again, and its id goes into the list of ended shows.
    ///
    /// Why: every page must drop a show that one page ended.
    pub fn end(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let position = self.position_of(request)?;
        let show = self.shows.remove(position);
        self.ended.retain(|ended| *ended != show.id);
        self.ended.push(show.id);
        if self.ended.len() > ENDED_MAXIMUM {
            self.ended.remove(0);
        }
        self.revision += 1;
        Ok(())
    }

    /// Does one POST /api/shows on this value.
    pub fn apply(&mut self, request: &Map<String, Value>, now_milliseconds: u64) -> Result<(), String> {
        match request.get("action").and_then(Value::as_str).unwrap_or_default() {
            "declare" => self.declare(request),
            "state" => self.set_state(request, now_milliseconds),
            "end" => self.end(request),
            _ => Err("action: declare, state or end".into()),
        }
    }

    /// Gives GET /api/shows.
    ///
    /// Why: the pages read the list of shows, and the parameters read the three lists of `SLOTS` entries (an empty
    /// text is a slot with no show) and the list of venue states.
    pub fn json(&self) -> Value {
        let in_slot = |slot: usize| self.shows.iter().find(|show| show.slot == slot);
        let list = |field: &dyn Fn(&Show) -> String| (1..=SLOTS).map(|slot| in_slot(slot).map(field).unwrap_or_default()).collect::<Vec<String>>();
        let mut shows: Vec<&Show> = self.shows.iter().collect();
        shows.sort_by_key(|show| show.slot);
        json!({
            "revision": self.revision,
            "known": self.known,
            "console": if self.known { self.console().word() } else { "" },
            "limit": ON_AIR_LIMIT,
            "shows": shows.iter().map(|show| json!({"slot": show.slot, "id": show.id, "label": show.label, "sport": show.sport, "venue": show.venue,
                "banks": show.banks, "first_bank": show.first_bank, "state": show.state.word(), "since": show.since})).collect::<Vec<Value>>(),
            "ended": self.ended,
            "states": list(&|show| show.state.word().to_string()),
            "names": list(&|show| show.label.clone()),
            "venues": list(&|show| show.venue.clone()),
            "venue_states": venues::venue_states_json(&self.shows),
        })
    }
}

/// Locks and gives the shows of this Tap, read from the files the first time. A poisoned lock still gives them.
fn shows() -> MutexGuard<'static, Shows> {
    static SHOWS: OnceLock<Mutex<Shows>> = OnceLock::new();
    SHOWS.get_or_init(|| Mutex::new(store::load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the time now in milliseconds since 1970.
fn now_milliseconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_millis() as u64).unwrap_or(0)
}

/// Gives GET /api/shows of this Tap.
pub fn status() -> Value {
    shows().json()
}

/// Does one POST /api/shows of this Tap, keeps the result in the files, and gives the new GET.
///
/// Why: the change is checked on a copy first, so that a refused request changes nothing.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let mut shows_now = shows();
    let mut changed = shows_now.clone();
    changed.apply(request, now_milliseconds())?;
    if changed != *shows_now {
        store::save(&changed);
        *shows_now = changed;
    }
    Ok(shows_now.json())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn object_of(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    pub(crate) fn declared(ids: &[(&str, &str)]) -> Shows {
        let mut shows = Shows::default();
        for (id, venue) in ids {
            shows.declare(&object_of(json!({"id": id, "label": id.to_uppercase(), "sport": "hockey", "venue": venue, "banks": 3}))).unwrap();
        }
        shows
    }

    fn state_of(shows: &mut Shows, id: &str, state: &str) -> Result<(), String> {
        shows.set_state(&object_of(json!({"id": id, "state": state})), 1000)
    }

    /// Two shows hold different states at the same time, and the console shows the strictest.
    #[test]
    fn two_states_at_once_and_the_strictest() {
        let mut shows = declared(&[("one", "arena"), ("two", "studio")]);
        assert_eq!(shows.json()["console"], "off_air");
        state_of(&mut shows, "one", "rehearse").unwrap();
        assert_eq!(shows.console(), OnAirState::Rehearse);
        state_of(&mut shows, "two", "on_air").unwrap();
        let answer = shows.json();
        assert_eq!((answer["states"][0].as_str(), answer["states"][1].as_str(), answer["states"][2].as_str()), (Some("rehearse"), Some("on_air"), Some("")));
        assert_eq!(answer["console"], "on_air");
        assert_eq!(answer["shows"][1]["since"], 1000);
        assert_eq!(answer["names"][1], "TWO");
        assert_eq!(answer["venues"].as_array().unwrap().len(), SLOTS);
        state_of(&mut shows, "two", "off_air").unwrap();
        assert_eq!(shows.console(), OnAirState::Rehearse);
    }

    /// A third show ON AIR is refused and changes nothing; REHEARSE is never refused.
    #[test]
    fn a_third_show_on_air_is_refused() {
        let mut shows = declared(&[("one", "arena"), ("two", "arena"), ("three", "arena")]);
        state_of(&mut shows, "one", "on_air").unwrap();
        state_of(&mut shows, "two", "on_air").unwrap();
        let before = shows.clone();
        assert_eq!(state_of(&mut shows, "three", "on_air").unwrap_err(), LIMIT_WORDS);
        assert_eq!(shows, before);
        state_of(&mut shows, "three", "rehearse").unwrap();
        shows.set_state(&object_of(json!({"slot": 1, "state": "off_air"})), 5).unwrap();
        state_of(&mut shows, "three", "on_air").unwrap();
        assert!(state_of(&mut shows, "three", "").is_err(), "the empty state cannot be set");
        assert!(shows.set_state(&object_of(json!({"slot": 9, "state": "on_air"})), 5).is_err());
    }

    /// Leaving OFF AIR takes a block of banks that no other show holds; with none free the block is null.
    #[test]
    fn blocks_of_banks() {
        let mut shows = declared(&[("one", "arena"), ("two", "arena")]);
        state_of(&mut shows, "one", "rehearse").unwrap();
        state_of(&mut shows, "two", "on_air").unwrap();
        assert_eq!((shows.shows[0].first_bank, shows.shows[1].first_bank), (Some(0), Some(3)));
        // a show that comes back takes the block it had
        state_of(&mut shows, "one", "off_air").unwrap();
        state_of(&mut shows, "one", "on_air").unwrap();
        assert_eq!(shows.shows[0].first_bank, Some(0));
        // six shows of three banks: the sixth has no block
        let mut many = Shows::default();
        for number in 1..=6 {
            many.declare(&object_of(json!({"id": format!("show{number}"), "banks": 3}))).unwrap();
            many.set_state(&object_of(json!({"slot": number, "state": "rehearse"})), 1).unwrap();
        }
        assert_eq!(many.shows[4].first_bank, Some(12));
        assert_eq!(many.shows[5].first_bank, None);
        assert_eq!(many.json()["shows"][5]["first_bank"], Value::Null);
    }

    /// A declared show takes the lowest free slot; an ended show frees its slot and is listed as ended.
    #[test]
    fn declare_and_end() {
        let mut shows = declared(&[("one", "arena"), ("two", "arena"), ("three", "arena")]);
        assert!(shows.known);
        shows.end(&object_of(json!({"id": "two"}))).unwrap();
        assert_eq!(shows.ended, ["two"]);
        shows.declare(&object_of(json!({"id": "four", "label": "FOUR"}))).unwrap();
        assert_eq!(shows.shows.iter().find(|show| show.id == "four").unwrap().slot, 2);
        // a second declare updates, and a show declared again is no longer ended
        shows.declare(&object_of(json!({"id": "four", "venue": "studio"}))).unwrap();
        assert_eq!(shows.shows.iter().filter(|show| show.id == "four").count(), 1);
        assert_eq!(shows.json()["venues"][1], "studio");
        shows.declare(&object_of(json!({"id": "two"}))).unwrap();
        assert!(shows.ended.is_empty());
        assert!(shows.declare(&object_of(json!({"label": "NO ID"}))).is_err());
        assert!(shows.declare(&object_of(json!({"id": "five", "banks": 99}))).is_err());
        let mut full = Shows::default();
        for number in 1..=SLOTS {
            full.declare(&object_of(json!({"id": format!("show{number}")}))).unwrap();
        }
        assert_eq!(full.declare(&object_of(json!({"id": "one more"}))).unwrap_err(), "END A SHOW FIRST");
        assert!(full.apply(&object_of(json!({"action": "nothing"})), 1).is_err());
    }

    /// Before any show was declared, the console state is not known: the empty word, never a false OFF AIR.
    #[test]
    fn not_known_at_first() {
        let shows = Shows::default();
        let answer = shows.json();
        assert_eq!((answer["known"].as_bool(), answer["console"].as_str()), (Some(false), Some("")));
        assert!(answer["states"].as_array().unwrap().iter().all(|state| state == ""));
    }
}
