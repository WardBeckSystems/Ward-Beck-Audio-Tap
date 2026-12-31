// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state of each venue, from the shows in it (XTM (Ward-Beck XTM console) #450).
//!
//! Why a separate file: the ON AIR light of a venue follows this one rule, apart from the shows themselves. Nothing
//! is stored here: the state of a venue is the strictest state of its shows. Microphones, faders and cameras do not
//! change it, so the light stays lit for the whole show.

use crate::{OnAirState, Show};
use serde_json::{json, Value};

/// The venues, in the order of the console (XTM Timer.WBSps.ca web/sports/profiles.ts VENUES).
pub const VENUES: [&str; 8] = ["stage", "arena", "stadium", "studio", "gathering", "audience", "concerthall", "openfield"];

/// Gives the state of each venue, in the order of `VENUES`: the strictest state of the shows in it.
///
/// Why: with two shows in one venue, the light goes out only when both are OFF AIR.
pub fn venue_states(shows: &[Show]) -> [OnAirState; 8] {
    std::array::from_fn(|position| shows.iter().filter(|show| show.venue == VENUES[position]).map(|show| show.state).max().unwrap_or_default())
}

/// Gives the list `venue_states` of GET /api/shows: all eight venues, always, each with its state, the boolean
/// `on_air` (true only when ON AIR, never in REHEARSE) and the slots of its shows.
///
/// Why: the parameters `venue/<name>/state` and `venue/<name>/on_air` read this list at a fixed position.
pub fn venue_states_json(shows: &[Show]) -> Vec<Value> {
    let states = venue_states(shows);
    VENUES
        .iter()
        .zip(states)
        .map(|(name, state)| {
            let mut slots: Vec<usize> = shows.iter().filter(|show| show.venue == *name).map(|show| show.slot).collect();
            slots.sort_unstable();
            json!({"name": name, "state": state.word(), "on_air": state == OnAirState::OnAir, "shows": slots})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{declared, object_of};

    fn set(shows: &mut crate::Shows, id: &str, state: &str) {
        shows.set_state(&object_of(json!({"id": id, "state": state})), 1).unwrap();
    }

    /// Two shows in one venue: the venue is off air only when both are off air.
    #[test]
    fn two_shows_in_one_venue() {
        let mut shows = declared(&[("one", "arena"), ("two", "arena")]);
        set(&mut shows, "one", "on_air");
        set(&mut shows, "two", "rehearse");
        assert_eq!(venue_states(&shows.shows)[1], OnAirState::OnAir);
        set(&mut shows, "one", "off_air");
        assert_eq!(venue_states(&shows.shows)[1], OnAirState::Rehearse);
        assert_eq!(shows.json()["venue_states"][1], json!({"name": "arena", "state": "rehearse", "on_air": false, "shows": [1, 2]}));
        set(&mut shows, "two", "off_air");
        assert_eq!(venue_states(&shows.shows), [OnAirState::OffAir; 8]);
    }

    /// Two venues with two shows: each venue follows its own show only. A show that moves takes its state with it.
    #[test]
    fn two_venues() {
        let mut shows = declared(&[("one", "arena"), ("two", "studio")]);
        set(&mut shows, "one", "on_air");
        let states = venue_states(&shows.shows);
        assert_eq!((states[1], states[3]), (OnAirState::OnAir, OnAirState::OffAir));
        shows.declare(&object_of(json!({"id": "one", "venue": "stadium"}))).unwrap();
        let states = venue_states(&shows.shows);
        assert_eq!((states[1], states[2]), (OnAirState::OffAir, OnAirState::OnAir));
        shows.end(&object_of(json!({"id": "one"}))).unwrap();
        assert_eq!(venue_states(&shows.shows), [OnAirState::OffAir; 8]);
        assert_eq!(shows.json()["venue_states"].as_array().unwrap().len(), 8);
    }
}
