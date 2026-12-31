// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
use super::*;
use crate::tests::{operator, values_of, write_wave, Folder, EXPORT, TAKE};
use crate::{Edit, Source};

fn heard(tempo: f64, note: usize) -> Result<HeardMusic, String> {
    Ok(HeardMusic { seconds: 180.0, is_whole: true, tempo: Ok(HeardTempo { beats_per_minute: tempo, confidence: 0.9 }), key: Ok(HeardKey { note, mode: Mode::Minor, confidence: 0.8 }) })
}

#[test]
fn what_was_heard_never_replaces_what_a_person_declared() {
    let folder = Folder::new("music");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let declared = json!({"tempo": 60.0, "key": {"tonic": "Gb", "mode": "major"}});
    let before = store.add(TAKE, "music", &declared, &operator()).unwrap();
    store.keep_heard_music(TAKE, 1, &heard(120.0, 9)).unwrap();
    store.keep_heard_music(TAKE, 1, &heard(121.0, 9)).unwrap();
    // The entry, its source and the revision are as they were.
    assert_eq!(store.asset(TAKE).unwrap(), before);
    let answer = store.heard_music(TAKE).unwrap();
    assert_eq!((&answer["tempo"]["beats_per_minute"], &answer["key"]["name"]), (&json!(121.0), &json!("A minor")));
    // And no part of the Tap can write an entry of this type.
    let entry = before["entries"]["music"][0]["entry_id"].as_i64().unwrap();
    let measured = Edit::by_system(Source::of("measurement"));
    for result in [store.add(TAKE, "music", &json!({"tempo": 90.0}), &measured), store.change(TAKE, entry, &json!({"tempo": 90.0}), &measured), store.remove(TAKE, entry, &measured)] {
        assert!(matches!(&result, Err(Error::Refused(reason)) if reason.contains("only a person")), "{result:?}");
    }
    assert_eq!(values_of(&store.asset(TAKE).unwrap(), "music"), [declared]);
}

#[test]
fn an_unknown_value_has_its_reason_and_each_asset_is_heard_once() {
    let folder = Folder::new("music-unknown");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, &[0; 600], &[]);
    store.register_file(&path).unwrap();
    // This one has no file to listen to.
    store.register_asset(EXPORT).unwrap();
    assert_eq!((store.not_heard(1, 10).unwrap(), store.heard_music(TAKE).unwrap()), (vec![TAKE.to_string()], Value::Null));
    let unknown = Ok(HeardMusic { seconds: 0.01, is_whole: true, tempo: Err("too short".into()), key: Err("no notes".into()) });
    store.keep_heard_music(TAKE, 1, &unknown).unwrap();
    let answer = store.heard_music(TAKE).unwrap();
    assert_eq!((&answer["tempo"], &answer["key"], &answer["is_whole"]), (&json!({"unknown": "too short"}), &json!({"unknown": "no notes"}), &json!(true)));
    assert!(store.not_heard(1, 10).unwrap().is_empty() && store.not_heard(2, 10).unwrap().len() == 1);
    store.keep_heard_music(TAKE, 2, &Err("the disk is gone".into())).unwrap();
    assert_eq!(store.heard_music(TAKE).unwrap()["failure"], "the disk is gone");
    assert!(matches!(store.keep_heard_music("019b7212-0000-7000-8000-00000000000f", 1, &unknown), Err(Error::NotFound(_))));
}

#[test]
fn only_a_file_that_is_the_asset_is_listened_to() {
    let folder = Folder::new("music-file");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, &[0; 600], &[]);
    store.register_file(&path).unwrap();
    assert_eq!(store.file_of(TAKE).unwrap(), path);
    // Another recording is now at its place.
    std::fs::remove_file(&path).unwrap();
    write_wave(&path, EXPORT, None, &[1; 600], &[]);
    assert!(matches!(store.file_of(TAKE), Err(Error::NotFound(_))));
}

#[test]
fn a_key_is_read_as_people_write_it() {
    for (text, note, mode) in [("F# minor", 6, Some(Mode::Minor)), ("Gbm", 6, Some(Mode::Minor)), ("b", 11, None), ("Bb", 10, None), ("bb MAJOR", 10, Some(Mode::Major)), ("C♯min", 1, Some(Mode::Minor)), (" Cb ", 11, None), ("AM", 9, Some(Mode::Major))] {
        assert_eq!(read_key(text), Some((note, mode)), "{text}");
    }
    for text in ["", "H", "major", "C dorian", "é minor", "12"] {
        assert_eq!(read_key(text), None, "{text}");
    }
}

#[test]
fn a_wrong_value_is_refused_with_its_reason() {
    for (value, reason) in [
        (json!({}), "a tempo or a key"),
        (json!({"note": "fast"}), "a tempo or a key"),
        (json!({"tempo": 0.0}), "from 10 to 400"),
        (json!({"key": {"tonic": "H", "mode": "minor"}}), "is not a note"),
        (json!({"key": {"tonic": "C", "mode": "dorian"}}), "unknown variant"),
        (json!({"tempo": 90.0, "note": ""}), "is empty"),
        (json!({"bpm": 90.0}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Music>().check)(&value);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{value}: {result:?}");
    }
}
