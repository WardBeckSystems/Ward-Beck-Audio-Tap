// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the version stacks: the record.

use super::*;
use crate::tests::{check_schema, found, operator, write_wave, Folder, EXPORT, TAKE};
use crate::types::relations::Relation;

const MIX: &str = "019b7212-0000-7000-8000-000000000021";
const STEM: &str = "019b7212-0000-7000-8000-000000000022";
const UNKNOWN: &str = "019b7212-0000-7000-8000-00000000002f";

fn session(folder: &Folder) -> Store {
    let store = folder.store();
    for uuid in [TAKE, MIX, STEM] {
        store.register_asset(uuid).unwrap();
    }
    store
}

fn save(store: &Store, stack: Value) -> Result<Value> {
    store.save_stack(&serde_json::from_value(stack).unwrap(), &operator())
}

#[track_caller]
fn refusal<Good: std::fmt::Debug>(result: Result<Good>, reason: &str) {
    let error = result.unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
}

fn member_list(stack: &Value) -> Vec<(&str, &str)> {
    stack["members"].as_array().unwrap().iter().map(|member| (member["uuid"].as_str().unwrap(), member["role"].as_str().unwrap())).collect()
}

#[test]
fn a_stack_has_its_members_in_order_with_role_note_and_the_current_one() {
    let folder = Folder::new("stacks");
    let store = session(&folder);
    store.add(MIX, "versions", &json!({"label": "Mix 2"}), &operator()).unwrap();
    let made = save(&store, json!({"title": {"language": "en", "text": "Winter song"}, "note": "from the second evening", "current": MIX, "members": [
        {"uuid": MIX, "role": "mix", "note": "with the choir"}, {"uuid": TAKE, "role": "take"}, {"uuid": STEM, "role": "stem"}]})).unwrap();
    let uuid = made["uuid"].as_str().unwrap();
    assert_eq!(member_list(&made), [(MIX, "mix"), (TAKE, "take"), (STEM, "stem")]);
    assert_eq!((&made["current"], &made["note"], &made["members"][0]["note"]), (&json!(MIX), &json!("from the second evening"), &json!("with the choir")));
    assert_eq!((&made["members"][0]["is_current"], &made["members"][0]["versions"][0]["label"], &made["members"][1]["form"]), (&json!(true), &json!("Mix 2"), &json!(null)));
    assert_eq!((store.stack(uuid).unwrap(), store.stacks_with(TAKE).unwrap(), store.stacks(0, 9).unwrap()), (made.clone(), json!([made]), json!([made])));
    // It is in the graph, in the search and in the document, with no second list.
    assert_eq!(store.lineage(STEM).unwrap()["ancestors"], json!([{"uuid": uuid, "steps": 1, "in_catalogue": true}]));
    assert_eq!(found(&store, "choir"), ["with the choir"]);
    let document = store.ebucore(uuid).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains("hasVersion") && document.contains(MIX) && document.contains("Winter song"), "{document}");

    // Another order, another current one, and a member less. A place goes with its member.
    store.place_in_stack(uuid, STEM, Some(-480), &operator()).unwrap();
    store.place_in_stack(uuid, TAKE, Some(12), &operator()).unwrap();
    let changed = save(&store, json!({"uuid": uuid, "current": TAKE, "members": [{"uuid": TAKE, "role": "take"}, {"uuid": MIX, "role": "master"}]})).unwrap();
    assert_eq!((member_list(&changed), &changed["current"], &changed["note"]), (vec![(TAKE, "take"), (MIX, "master")], &json!(TAKE), &json!(null)));
    assert_eq!(changed["members"][0]["place"], 12);
    let again = save(&store, json!({"uuid": uuid, "members": [{"uuid": TAKE, "role": "take"}, {"uuid": STEM, "role": "stem"}]})).unwrap();
    assert_eq!((&again["current"], &again["members"][1]["place"]), (&json!(null), &json!(null)));
    assert_eq!(again["titles"][0]["texts"][0]["text"], "Winter song");

    // Its end takes nothing else away.
    store.end_stack(uuid, &operator()).unwrap();
    refusal(store.stack(uuid), "no such stack");
    assert_eq!(store.stacks_with(TAKE).unwrap(), json!([]));
    assert_eq!(store.asset(uuid).unwrap()["entries"]["titles"][0]["value"]["texts"][0]["text"], "Winter song");
    assert!(store.asset(TAKE).is_ok());
}

/// An export file with a profile is written again after each edit of its asset. A stack is no edit of it.
#[test]
fn a_stack_changes_no_file_and_no_member() {
    let folder = Folder::new("stacks-files");
    let store = folder.store();
    let (take, export) = (folder.0.join("take.wav"), folder.0.join("export.wav"));
    write_wave(&take, TAKE, None, &[1; 6], &[]);
    write_wave(&export, EXPORT, Some("export"), &[2; 6], &[]);
    store.register_file(&take).unwrap();
    store.register_file(&export).unwrap();
    store.set_profile("all", &["titles".into(), "relations".into(), "versions".into()]).unwrap();
    store.set_file_profile(export.to_str().unwrap(), Some("all")).unwrap();
    while store.run_write_back().unwrap().is_some() {}
    let state = || ([&take, &export].map(|path| std::fs::read(path).unwrap()), [TAKE, EXPORT].map(|uuid| store.asset(uuid).unwrap()), store.write_backs().unwrap());
    let before = state();
    let made = save(&store, json!({"current": EXPORT, "members": [{"uuid": TAKE, "role": "take"}, {"uuid": EXPORT, "role": "mix"}]})).unwrap();
    let uuid = made["uuid"].as_str().unwrap();
    assert_eq!(made["members"][0]["form"], json!({"sample_rate": 48_000, "channels": 1, "samples": 2, "samples_of_day": 0x0707_0707_0707_0707i64}));
    store.place_in_stack(uuid, EXPORT, Some(5), &operator()).unwrap();
    save(&store, json!({"uuid": uuid, "members": [{"uuid": EXPORT, "role": "master"}]})).unwrap();
    store.end_stack(uuid, &operator()).unwrap();
    assert!(store.run_write_back().unwrap().is_none(), "nothing waits to be written");
    assert_eq!(state(), before);
}

#[test]
fn a_wrong_stack_is_refused_and_leaves_nothing() {
    let folder = Folder::new("stacks-wrong");
    let store = session(&folder);
    let made = save(&store, json!({"members": [{"uuid": TAKE, "role": "take"}]})).unwrap();
    let uuid = made["uuid"].as_str().unwrap();
    let count = store.counts().unwrap();
    let one = |uuid: &str| json!([{"uuid": uuid, "role": "mix"}]);
    for (stack, reason) in [
        (json!({"members": []}), "1 … 500 members"),
        (json!({"members": one(TAKE)}), "is in the stack"),
        (json!({"members": one(uuid)}), "is a stack"),
        (json!({"uuid": uuid, "members": one(uuid)}), "is a stack"),
        (json!({"members": one(UNKNOWN)}), "no such asset"),
        (json!({"uuid": UNKNOWN, "members": one(MIX)}), "no such asset"),
        (json!({"members": [{"uuid": MIX, "role": "mix"}, {"uuid": MIX, "role": "stem"}]}), "two times"),
        (json!({"members": one(MIX), "current": STEM}), "is not a member"),
        (json!({"members": one(MIX), "note": " "}), "the note is empty"),
        (json!({"uuid": uuid, "title": {"text": "New"}, "members": one(MIX)}), "title is for a new stack"),
    ] {
        refusal(save(&store, stack), reason);
    }
    assert_eq!((store.counts().unwrap(), store.stack(uuid).unwrap()), (count, made.clone()), "nothing of a refused stack is kept");
    assert!(serde_json::from_value::<Stack>(json!({"members": [{"uuid": MIX}]})).is_err(), "the role is not guessed");
    // An edit of an older state.
    let old = Edit { revision: Some(0), ..operator() };
    let stack: Stack = serde_json::from_value(json!({"uuid": uuid, "members": one(MIX)})).unwrap();
    assert!(matches!(store.save_stack(&stack, &old), Err(Error::Conflict(_))));
    assert!(matches!(store.place_in_stack(uuid, TAKE, Some(1), &old), Err(Error::Conflict(_))));
    assert!(matches!(store.end_stack(uuid, &old), Err(Error::Conflict(_))));
    refusal(store.place_in_stack(uuid, MIX, Some(1), &operator()), "is not in this stack");
    refusal(store.place_in_stack(uuid, TAKE, Some(i64::MAX), &operator()), "a place is from");
    // A recording that says itself that it is a version of the stack: shown, and not declared a second time.
    store.add(STEM, "relations", &json!({"relation": "isVersionOf", "target": {"asset": uuid}}), &operator()).unwrap();
    assert_eq!(store.stack(uuid).unwrap()["declared_by_themselves"], json!([STEM]));
    refusal(save(&store, json!({"uuid": uuid, "members": one(STEM)})), "have this relation already");
    // An asset with versions of its own becomes a stack only with all of them.
    let work = "019b7212-0000-7000-8000-000000000023";
    store.register_asset(work).unwrap();
    store.add(work, "relations", &json!({"relation": "hasVersion", "target": {"asset": MIX}}), &operator()).unwrap();
    store.register_asset(EXPORT).unwrap();
    refusal(save(&store, json!({"uuid": work, "members": one(EXPORT)})), "has the version");
    assert_eq!(member_list(&save(&store, json!({"uuid": work, "members": one(MIX)})).unwrap()), [(MIX, "mix")]);
}

/// A database of the program before the stacks gets their tables, and keeps what it had.
#[test]
fn an_older_database_gets_the_tables() {
    let folder = Folder::new("stacks-older");
    session(&folder);
    let connection = Connection::open(folder.database()).unwrap();
    connection.execute_batch("DROP TABLE stack_place; DROP TABLE stack; DELETE FROM migration WHERE part = 'stacks';").unwrap();
    drop(connection);
    let store = folder.store();
    assert_eq!(member_list(&save(&store, json!({"members": [{"uuid": TAKE, "role": "take"}]})).unwrap()), [(TAKE, "take")]);
    assert_eq!(Relation::NAME, "relations");
}
