// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the states.

use super::*;
use crate::tests::{operator, Folder, EXPORT, TAKE};
use crate::{Edit, Error, Source};

fn declared(why: &str) -> Declaration {
    Declaration { by: "A. Person".into(), why: why.into() }
}

/// Every pair of states: the ones in the list are taken, and every other one is refused.
#[test]
fn only_the_allowed_transitions_are_taken() {
    let folder = Folder::new("transitions");
    let store = folder.store();
    // How a new asset comes into each state.
    let ways: [&[State]; 5] = [&[State::Ingested], &[State::InCut], &[State::Approved], &[State::PurgeCandidate], &[State::Archived]];
    let mut number = 0;
    for (from, way) in State::EVERY.into_iter().zip(ways) {
        for to in State::EVERY {
            number += 1;
            let asset = format!("019b7212-0000-7000-8000-0000000002{number:02}");
            store.register_asset(&asset).unwrap();
            way.iter().for_each(|state| drop(store.set_state(&asset, *state, &declared("start")).unwrap()));
            let result = store.set_state(&asset, to, &declared("next"));
            if from.may_become().contains(&to) {
                assert_eq!(result.unwrap()["state"], json!(to));
            } else {
                assert!(matches!(result, Err(Error::Refused(reason)) if reason.contains("it can become")), "{from:?} to {to:?}");
                assert_eq!(store.life(&asset).unwrap()["state"], json!(from));
            }
        }
    }
}

#[test]
fn the_history_has_who_when_and_why_and_stays() {
    let folder = Folder::new("history");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    assert_eq!((&store.life(TAKE).unwrap()["state"], store.life(TAKE).unwrap()["history"].as_array().unwrap().len()), (&json!(null), 0));
    // The same reason two times is two changes.
    for state in [State::InCut, State::Ingested, State::InCut, State::Approved] {
        store.set_state(TAKE, state, &declared("for the evening show")).unwrap();
    }
    let life = store.life(TAKE).unwrap();
    let last = &life["history"][3];
    assert_eq!((&last["number"], &last["from"], &last["state"], &last["by"], &last["why"]), (&json!(4), &json!("in_cut"), &json!("approved"), &json!("A. Person"), &json!("for the evening show")));
    assert!(last["at"].as_str().unwrap().starts_with("20") && life["may_become"] == json!(["in_cut", "archived"]));
    let entry = store.asset(TAKE).unwrap()["entries"]["lifecycle"][0]["entry_id"].as_i64().unwrap();
    let system = Edit::by_system(Source::of("operator"));
    assert!(store.remove(TAKE, entry, &system).is_err() && store.remove(TAKE, entry, &operator()).is_err());
    assert!(store.write(|transaction| Ok(transaction.execute("DELETE FROM lifecycle_change", [])?)).is_err());
    // A part of the Tap that adds the value itself meets the same rules.
    assert!(store.add(TAKE, "lifecycle", &json!({"number": 5, "from": "approved", "state": "purge_candidate", "why": "x"}), &system).is_err());
    assert!(store.add(TAKE, "lifecycle", &json!({"number": 9, "from": "approved", "state": "in_cut", "why": "x"}), &system).is_err());
    // Nobody finds a reason or a name by the search, and no document has them.
    assert!(crate::tests::found(&store, "evening").is_empty());
    let document = store.ebucore(TAKE).unwrap();
    assert!(!document.contains("evening") && !document.contains("Person") && !document.contains("lifecycle"));
}

#[test]
fn a_hold_leaves_the_state_as_it_is_and_no_held_asset_becomes_a_purge_candidate() {
    let folder = Folder::new("state-and-hold");
    let store = folder.store();
    [TAKE, EXPORT].iter().for_each(|asset| drop(store.register_asset(asset).unwrap()));
    store.add(EXPORT, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": TAKE}}), &operator()).unwrap();
    store.set_state(TAKE, State::Archived, &declared("kept")).unwrap();
    store.set_state(EXPORT, State::PurgeCandidate, &declared("a copy")).unwrap();
    let hold = store.place_hold(EXPORT, &declared("a claim")).unwrap();
    let life = store.life(TAKE).unwrap();
    assert_eq!((&life["state"], &life["held"], &life["may_become"]), (&json!("archived"), &json!(true), &json!(["ingested"])));
    assert!(matches!(store.set_state(TAKE, State::PurgeCandidate, &declared("room")), Err(Error::Refused(reason)) if reason.contains("legal hold")));
    let list = store.purge_candidates(0, 10).unwrap();
    assert_eq!((&list["count"], &list["candidates"][0]["uuid"], &list["candidates"][0]["held"], &list["candidates"][0]["why"]), (&json!(1), &json!(EXPORT), &json!(true), &json!("a copy")));
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    assert_eq!((&store.life(TAKE).unwrap()["state"], &store.life(EXPORT).unwrap()["state"]), (&json!("archived"), &json!("purge_candidate")));
    store.set_state(TAKE, State::PurgeCandidate, &declared("room")).unwrap();
    store.set_state(EXPORT, State::Ingested, &declared("wanted again")).unwrap();
    let list = store.purge_candidates(0, 10).unwrap();
    assert_eq!((&list["count"], &list["candidates"][0]["uuid"], &list["candidates"][0]["held"]), (&json!(1), &json!(TAKE), &json!(false)));
    assert!(store.purge_candidates(0, 0).is_err());
}
