// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the states and the holds on the routes. The routes have one database, so lib.rs calls the first one from its test.

use super::*;
use crate::tests::{act, act_as, get, write_wave};
use wbs_common::guard::Caller;
use wbs_hold_gate::{may_go as may_file_go, File};

const TAKE: &str = "019b7212-0000-7000-8000-000000000020";
const COPY: &str = "019b7212-0000-7000-8000-000000000021";

fn codes(asset: &str) -> Vec<String> {
    let lines = ledger().history(Uuid::parse_str(asset).unwrap(), None, 100).unwrap().lines;
    // The code or the outcome, or the event when it has neither: the registration of the file.
    lines.iter().rev().map(|line| ["code", "outcome", "event"].iter().find_map(|key| line.entry[*key].as_str()).unwrap().to_string()).collect()
}

/// Sends a request as this computer with the token of the Tap.
fn act_with_token(body: Value) -> (u16, Value) {
    act_as(Caller::ThisComputerWithToken, "/api/catalogue", &body)
}

fn may(asset: &str) -> std::result::Result<(), String> {
    may_file_go(&File { uuid: Some(asset), ..File::default() })
}

/// Checks the states, a hold on a file, its question as the other programs of the Tap ask it, and who may lift it.
pub(crate) fn states_holds_and_the_question_before_a_deletion() {
    let folder = wbs_log::test_folder().unwrap().join("holds");
    std::fs::create_dir_all(&folder).unwrap();
    let take = folder.canonicalize().unwrap().join("take.wav");
    write_wave(&take, TAKE);
    let who = |body: Value| { let mut body = body; body["by"] = json!("A. Person"); body["why"] = json!("the Smith matter"); body };
    assert_eq!((may(TAKE), may_file_go(&File::default())), (Ok(()), Ok(())), "no hold");
    let (status, answer) = act(who(json!({"action": "hold", "path": take})));
    assert_eq!((status, &answer["uuid"], &answer["held"], &answer["ledger_error"]), (200, &json!(TAKE), &json!(true), &json!(null)), "{answer}");
    let hold = answer["hold"].as_str().unwrap().to_string();
    assert_eq!(lost(None).unwrap().get(&hold), Some(&TAKE.to_string()), "it is missed when the database goes now");
    // What is made from it afterwards is held too.
    act(json!({"action": "register", "uuid": COPY}));
    assert_eq!(may(COPY), Ok(()));
    act(json!({"action": "add", "uuid": COPY, "data_type": "relations", "value": {"relation": "isDerivedFrom", "target": {"asset": TAKE}}}));
    assert!(may(TAKE).unwrap_err().contains(&hold) && may(COPY).unwrap_err().contains("belongs to") && may_file_go(&File::default()).is_err());
    assert!(may_file_go(&File { uuid: Some("019b7212-0000-7000-8000-000000000022"), path: Some(&take), ..File::default() }).is_err(), "by its place");
    assert_eq!(get(&format!("held={TAKE},{COPY},{}", crate::tests::ASSET)).1["answers"][2]["may_go"], json!(true));
    for query in ["held=take".to_string(), format!("held={TAKE},{COPY}&path=/x"), format!("held={TAKE}&source=take"), "lifecycle=x".into(), "purge=x".into(), "purge=0&limit=0".into()] {
        assert_eq!(get(&query).0, 400, "{query}");
    }
    check_states(&who);
    // The file goes in a way that the Tap cannot stop: it is seen, told and written down.
    assert_eq!(act(json!({"action": "look_at_held"})).1["files"]["without_file"], json!([COPY]), "nobody ever saw a file of it");
    std::fs::remove_file(&take).unwrap();
    let (_, answer) = act(json!({"action": "look_at_held"}));
    assert_eq!((&answer["files"]["files"][0]["path"], &answer["files"]["files"][0]["outcome"]), (&json!(take), &json!("missing")));
    act(json!({"action": "look_at_held"}));
    // Who may lift it: a privileged action on this computer with the token. A list of names of the owner narrows it.
    let lift = who(json!({"action": "lift", "hold": hold}));
    std::env::set_var(LIFTED_BY, "B. Person, C. Person");
    assert!(act_with_token(lift.clone()).1["error"].as_str().unwrap().contains("this person may not"));
    assert_eq!((may(TAKE).is_err(), &get("holds=1").1["lifted_by"]), (true, &json!(["B. Person", "C. Person"])));
    std::env::remove_var(LIFTED_BY);
    assert_eq!(get("holds=1").1["lifted_by"], json!([]), "no list: every name is taken, the caller decides");
    // The name alone is no proof: everybody can read it in the history.
    for caller in [Caller::Inside, Caller::AnotherComputer, Caller::ThisComputer] {
        let (status, answer) = act_as(caller, "/api/catalogue", &lift);
        assert!(status == 400 && answer["error"].as_str().unwrap().contains("a privileged action is not for"), "{answer}");
    }
    assert!(may(TAKE).is_err());
    let (status, answer) = act_with_token(lift.clone());
    assert_eq!((status, &answer["held"], &answer["state"]), (200, &json!(false), &json!("archived")), "the state before the hold");
    assert_eq!((act_with_token(lift).0, may(TAKE), may(COPY)), (400, Ok(()), Ok(())));
    // The history of the catalogue has who lifted it and why; the ledger below has that it happened.
    let history = get(&format!("lifecycle={TAKE}")).1["hold_history"].clone();
    assert_eq!((&history[1]["event"], &history[1]["by"], &history[1]["why"], &history[1]["hold"]), (&json!("lifted"), &json!("A. Person"), &json!("the Smith matter"), &json!(hold)), "{history}");
    // Each step one time, with no name and no reason.
    assert_eq!(codes(TAKE), ["made".to_string(), format!("hold-placed-{hold}"), "state-in-cut".into(), "state-approved".into(), "state-archived".into(), "missing".into(), format!("hold-lifted-{hold}")]);
    let text: String = std::fs::read_dir(ledger().chain.folder()).unwrap().flatten().map(|file| std::fs::read_to_string(file.path()).unwrap_or_default()).collect();
    let log = std::fs::read_to_string(wbs_log::log_path()).unwrap();
    assert!(![text, log].iter().any(|text| text.contains("Person") || text.contains("Smith")));
    check_lost_hold();
}

fn check_states(who: &dyn Fn(Value) -> Value) {
    let set = |asset: &str, state: &str| act(who(json!({"action": "state", "uuid": asset, "state": state})));
    ["in_cut", "approved", "archived"].iter().for_each(|state| assert_eq!(set(TAKE, state).0, 200));
    assert!(set(TAKE, "purge_candidate").1["error"].as_str().unwrap().contains("legal hold"));
    assert!(set(TAKE, "approved").1["error"].as_str().unwrap().contains("it can become"));
    assert_eq!((set(TAKE, "legal_hold").0, act(json!({"action": "state", "uuid": TAKE, "state": "ingested"})).0), (400, 400), "no such state, and nobody said who");
    let (_, life) = get(&format!("lifecycle={TAKE}"));
    assert_eq!((&life["state"], &life["history"][2]["by"], &life["history"][2]["why"], &life["may_become"]), (&json!("archived"), &json!("A. Person"), &json!("the Smith matter"), &json!(["ingested"])));
    assert_eq!(set(crate::tests::ASSET, "purge_candidate").0, 200);
    let (_, list) = get("purge=0");
    assert_eq!((&list["count"], &list["candidates"][0]["uuid"], &list["candidates"][0]["held"]), (&json!(1), &json!(crate::tests::ASSET), &json!(false)));
}

/// A hold that only the ledger has: the database is not the one that it was.
fn check_lost_hold() {
    let hold = "019b7212-0000-7000-8000-0000000000aa";
    record(TAKE, &format!("{PLACED}{hold}")).unwrap();
    assert_eq!(may(COPY), Ok(()), "the ledger is read one time");
    *OPEN.lock().unwrap() = None;
    assert!(may(COPY).unwrap_err().contains("has lost the legal hold"), "nobody knows what it covers");
    assert_eq!(get("holds=1").1["lost"], json!([{"hold": hold, "asset": TAKE}]));
    let (status, answer) = act_with_token(json!({"action": "lift", "hold": hold, "by": "A. Person", "why": "found out"}));
    assert_eq!((status, &answer["was_lost"], may(COPY)), (200, &json!(true), Ok(())));
    *OPEN.lock().unwrap() = None;
    assert_eq!(may(COPY), Ok(()), "also after the next start");
}

#[test]
fn without_a_database_the_ledger_decides() {
    let folder = std::env::temp_dir().join(format!("wbs-catalogue-ledger-{}", std::process::id()));
    let ledger = Ledger::new(&folder);
    assert_eq!(read_open(&ledger).unwrap(), Open::default(), "no ledger yet");
    let asset = Uuid::parse_str(TAKE).unwrap();
    for code in ["hold-placed-1", "hold-placed-2", "state-in-cut", "hold-lifted-1"] {
        ledger.record(&Entry { code: Some(code.into()), ..Entry::new(Event::Changed, asset, ActorKind::Person, PROGRAM) }).unwrap();
    }
    assert_eq!(read_open(&ledger).unwrap(), Open { holds: BTreeMap::from([("2".into(), TAKE.into())]), unreadable: 0 });
    std::fs::remove_dir_all(&folder).unwrap();
}
