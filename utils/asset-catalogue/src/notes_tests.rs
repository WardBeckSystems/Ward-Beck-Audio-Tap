// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the edits of the review notes (WardBeckSystems/WBSps.ca-Site-building-tools#157).

use super::*;
use crate::tests::{found, operator, Folder, EXPORT, TAKE};

fn note(identifier: &str) -> Value {
    json!({"identifier": identifier, "text": "The alto is too loud", "position": {"sample": 480, "sample_rate": 48_000}, "agent": {"who": "person", "names": [{"text": "Testa Undeclared"}]}})
}

fn state(state: State) -> NoteChange {
    NoteChange { state: Some(state), ..NoteChange::default() }
}

#[test]
fn a_note_and_an_answer_that_are_sent_twice_are_kept_once() {
    let folder = Folder::new("notes-once");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let first = store.add_note(TAKE, &note("one"), &operator()).unwrap();
    assert_eq!((&first["known"], &first["note"]["state"], &first["note"]["type"]["label"], &first["revision"]), (&json!(false), &json!("open"), &json!("review note"), &json!(1)));
    assert!(first["note"]["written_at"].as_str().unwrap().ends_with('Z'));
    let reply = json!({"identifier": "answer one", "text": "Lower now", "agent": {"who": "person", "names": [{"text": "Riposta Undeclared"}]}});
    assert_eq!(store.answer_note(TAKE, "one", &reply, &operator()).unwrap()["note"]["state"], "answered");
    // The page did not hear the answers and sends both again.
    let again = store.add_note(TAKE, &note("one"), &operator()).unwrap();
    assert_eq!((&again["known"], again["note"]["answers"].as_array().unwrap().len()), (&json!(true), 1));
    assert_eq!(store.answer_note(TAKE, "one", &reply, &operator()).unwrap()["revision"], 2);
    assert_eq!(store.notes(TAKE).unwrap()["notes"].as_array().unwrap().len(), 1);
    assert_eq!((found(&store, "lower").len(), found(&store, "alto").len(), found(&store, "riposta").len()), (1, 1, 1));
}

#[test]
fn two_editors_do_not_overwrite_each_other() {
    let folder = Folder::new("notes-conflict");
    let (store, other) = (folder.store(), folder.store());
    store.register_asset(TAKE).unwrap();
    let read = store.add_note(TAKE, &note("one"), &operator()).unwrap()["revision"].as_i64().unwrap();
    // Another note, and a title, do not change this one.
    store.add_note(TAKE, &note("two"), &operator()).unwrap();
    store.add(TAKE, "titles", &crate::tests::main_title("en", "Concert"), &operator()).unwrap();
    // Both answer, and both answers stay.
    store.answer_note(TAKE, "one", &json!({"identifier": "a", "text": "Yes"}), &operator()).unwrap();
    other.answer_note(TAKE, "one", &json!({"identifier": "b", "text": "No"}), &operator()).unwrap();
    // The first editor did not see them, so the note is not closed over them.
    let result = store.change_note(TAKE, "one", &state(State::Done), read, &operator());
    assert!(matches!(&result, Err(Error::Conflict(reason)) if reason.contains("at revision")), "{result:?}");
    let now = store.notes(TAKE).unwrap()["notes"][0].clone();
    assert_eq!((now["note"]["answers"].as_array().unwrap().len(), &now["note"]["state"]), (2, &json!("answered")));
    let done = store.change_note(TAKE, "one", &state(State::Done), now["revision"].as_i64().unwrap(), &operator()).unwrap();
    assert_eq!(done["note"]["state"], "done");
    // The same change again is no conflict: it is there. An answer does not open the note.
    assert_eq!(other.change_note(TAKE, "one", &state(State::Done), read, &operator()).unwrap()["known"], true);
    assert_eq!(other.answer_note(TAKE, "one", &json!({"identifier": "c", "text": "Thanks"}), &operator()).unwrap()["note"]["state"], "done");
    // The text of the other note is changed by its own revision.
    let text = NoteChange { text: Some("The alto is right".into()), ..NoteChange::default() };
    assert!(matches!(store.change_note(TAKE, "two", &text, 1, &operator()), Err(Error::Conflict(_))));
    store.change_note(TAKE, "two", &text, 2, &operator()).unwrap();
    assert_eq!((found(&store, "right").len(), found(&store, "loud").len()), (1, 1));
}

#[test]
fn a_note_leaves_no_name_and_its_document_makes_no_second_note() {
    let folder = Folder::new("notes-private");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    store.add_note(TAKE, &note("one"), &operator()).unwrap();
    store.answer_note(TAKE, "one", &json!({"identifier": "a", "text": "Lower now", "agent": {"who": "person", "names": [{"text": "Riposta Undeclared"}]}}), &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    crate::tests::check_schema(&folder, &document);
    assert!(document.contains("too loud") && !document.contains("Undeclared") && !document.contains("Lower now"), "{document}");
    assert_eq!(store.import_ebucore(TAKE, &document, &operator()).unwrap().0.added, 0);
    assert_eq!(store.notes(TAKE).unwrap()["notes"].as_array().unwrap().len(), 1);
    // From the document of another asset it is a note again. Nobody said how far it is.
    store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(store.notes(EXPORT).unwrap()["notes"][0]["note"].get("state"), None);
}

#[test]
fn a_wrong_note_is_refused_with_its_reason() {
    let folder = Folder::new("notes-refused");
    let store = folder.store();
    assert!(matches!(store.add_note(TAKE, &note("one"), &operator()), Err(Error::NotFound(_))));
    assert!(matches!(store.notes(TAKE), Err(Error::NotFound(_))));
    store.register_asset(TAKE).unwrap();
    for (key, value, reason) in [
        ("identifier", json!(null), "needs an identifier"),
        ("text", json!(" "), "is empty"),
        ("text", json!("a\u{0}b"), "control character"),
        ("type", json!({"label": "caption"}), "the type of a note"),
        ("state", json!("closed"), "unknown variant"),
        ("written_at", json!("yesterday"), "written_at"),
        ("written_at", json!("2026-12-31T10:00:00"), "written_at"),
        ("answers", json!([{"identifier": "a", "text": "x"}, {"identifier": "a", "text": "y"}]), "two answers"),
        ("position", json!({"sample": -1, "sample_rate": 48_000}), "sample is 0 or more"),
        ("author", json!("A"), "unknown field"),
    ] {
        let mut wrong = note("one");
        wrong[key] = value;
        let result = store.add_note(TAKE, &wrong, &operator());
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{wrong}: {result:?}");
    }
    let caption = json!({"text": "Hello", "position": {"sample": 0, "sample_rate": 48_000}, "state": "open"});
    assert!(matches!(store.add(TAKE, "text_lines", &caption, &operator()), Err(Error::Refused(reason)) if reason.contains("only a line with the type")));
    assert!(matches!(store.answer_note(TAKE, "nobody", &json!({"identifier": "a", "text": "x"}), &operator()), Err(Error::NotFound(_))));
}

/// A database of the program before the review notes keeps its lines.
#[test]
fn the_lines_of_an_older_database_stay() {
    let folder = Folder::new("notes-older");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.add(TAKE, "text_lines", &json!({"text": "An old note", "type": {"label": "review note"}, "position": {"sample": 1, "sample_rate": 48_000}}), &operator()).unwrap();
    drop(store);
    // The tables as they were before the second migration.
    let connection = rusqlite::Connection::open(folder.database()).unwrap();
    connection.execute_batch("DROP TABLE text_line_answer; ALTER TABLE text_line DROP COLUMN written_at; ALTER TABLE text_line DROP COLUMN state; ALTER TABLE text_line DROP COLUMN line_revision; DELETE FROM migration WHERE part = 'text_lines' AND number = 2;").unwrap();
    drop(connection);
    let notes = folder.store().notes(TAKE).unwrap();
    assert_eq!((&notes["notes"][0]["note"]["text"], &notes["notes"][0]["revision"]), (&json!("An old note"), &json!(0)));
}

/// The tiers are asked for a note as for every value. Under a legal hold a note and an answer can still be added, and nothing that is
/// there can be changed.
#[test]
fn the_edits_of_a_note_ask_the_tiers_and_the_holds() {
    let folder = Folder::new("notes-tiers-and-hold");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.add_note(TAKE, &note("one"), &operator()).unwrap();
    let revision = store.answer_note(TAKE, "one", &json!({"identifier": "a", "text": "Lower now"}), &operator()).unwrap()["revision"].as_i64().unwrap();
    assert_eq!(store.history(Some(TAKE), None, 10).unwrap(), json!([]), "the descriptive tier has no history");
    // A timecode is technical, in a note too.
    let mut with_timecode = note("two");
    with_timecode["position"]["timecode"] = json!({"value": "10:00:00:00"});
    let result = store.add_note(TAKE, &with_timecode, &operator());
    assert!(matches!(&result, Err(Error::Refused(reason)) if reason.contains("technical tier")), "{result:?}");
    let hold = store.place_hold(TAKE, &crate::tests::declared("a claim")).unwrap();
    // What only adds stays possible: a person writes down what they hear in the held recording.
    assert_eq!(store.add_note(TAKE, &note("two"), &operator()).unwrap()["known"], json!(false));
    let answered = store.answer_note(TAKE, "one", &json!({"identifier": "b", "text": "Heard again under the hold"}), &operator()).unwrap();
    assert_eq!((answered["note"]["answers"].as_array().unwrap().len(), &answered["revision_before"]), (2, &json!(revision)));
    // What is there stays as it is: not the text, not the state, and no technical value comes in by a note.
    let newest = answered["revision"].as_i64().unwrap();
    let results = [
        store.change_note(TAKE, "one", &state(State::Done), newest, &operator()),
        store.change_note(TAKE, "one", &NoteChange { text: Some("Other words".into()), state: None }, newest, &operator()),
    ];
    assert!(results.iter().all(|result| matches!(result, Err(Error::Refused(reason)) if reason.contains(&hold))), "{results:?}");
    with_timecode["identifier"] = json!("three");
    let result = store.add_note(TAKE, &with_timecode, &operator());
    assert!(matches!(&result, Err(Error::Refused(reason)) if reason.contains("technical tier")), "{result:?}");
    let notes = store.notes(TAKE).unwrap();
    assert_eq!((notes["notes"].as_array().unwrap().len(), &notes["notes"][0]["note"]["text"]), (2, &json!(note("one")["text"])));
}
