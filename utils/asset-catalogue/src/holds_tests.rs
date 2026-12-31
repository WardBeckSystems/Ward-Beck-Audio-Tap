// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the holds.

use super::*;
use crate::tests::{operator, write_wave, Folder, EXPORT, TAKE};

pub(crate) fn declared(why: &str) -> Declaration {
    Declaration { by: "A. Person".into(), why: why.into() }
}

/// Gives the UUID (Universally Unique Identifier) of a test asset.
fn numbered(number: usize) -> String {
    format!("019b7212-0000-7000-8000-0000000001{number:02}")
}

fn relate(store: &Store, asset: &str, relation: &str, target: &str) -> i64 {
    let asset = store.add(asset, "relations", &json!({"relation": relation, "target": {"asset": target}}), &operator()).unwrap();
    asset["entries"]["relations"].as_array().unwrap().last().unwrap()["entry_id"].as_i64().unwrap()
}

fn is_held(store: &Store, asset: &str) -> bool {
    let question = Question { uuid: Some(asset.into()), ..Question::default() };
    let reason = store.why_held(&question).unwrap();
    assert_eq!(reason.is_some(), store.covering(asset).unwrap().is_held());
    reason.is_some()
}

fn refusal<Good: std::fmt::Debug>(result: Result<Good>) -> String {
    match result {
        Err(Error::Refused(reason)) => reason,
        other => panic!("not refused: {other:?}"),
    }
}

/// 0 is the source of 1, 1 that of 2 and of 3. 4 is a mix with 1 as a part, and 5 another part of it. 6 is a copy of 2 in another
/// format. 7 requires 2. 8 follows 2 in a sequence and 9 is related to it.
fn family(folder: &Folder) -> Store {
    let store = folder.store();
    (0..10).for_each(|number| drop(store.register_asset(&numbered(number)).unwrap()));
    for (asset, relation, target) in [(1, "isDerivedFrom", 0), (2, "isDerivedFrom", 1), (3, "isVersionOf", 1), (1, "isPartOf", 4), (4, "hasPart", 5), (6, "isFormatOf", 2), (7, "requires", 2), (8, "followsInSequence", 2), (9, "isRelatedTo", 2)] {
        relate(&store, &numbered(asset), relation, &numbered(target));
    }
    store
}

fn held(store: &Store) -> Vec<usize> {
    (0..10).filter(|number| is_held(store, &numbered(*number))).collect()
}

#[test]
fn a_hold_covers_what_is_needed_and_what_came_of_it_and_not_what_is_beside() {
    let folder = Folder::new("hold-covers");
    let store = family(&folder);
    assert!(held(&store).is_empty());
    // Each start alone: (the held one, all that it covers).
    for (start, covered) in [(2, vec![0, 1, 2, 6, 7]), (0, vec![0, 1, 2, 3, 4, 6, 7]), (3, vec![0, 1, 3]), (5, vec![4, 5]), (4, vec![0, 1, 4, 5]), (8, vec![8]), (9, vec![9])] {
        let hold = store.place_hold(&numbered(start), &declared("a claim")).unwrap();
        assert_eq!(held(&store), covered, "from {start}");
        assert_eq!(store.active_holds().unwrap()[0]["covers"], json!(covered.len()));
        store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
        assert!(held(&store).is_empty());
    }
}

#[test]
fn two_holds_are_lifted_one_by_one_and_the_history_stays() {
    let folder = Folder::new("two-holds");
    let store = family(&folder);
    let (first, second) = (store.place_hold(&numbered(0), &declared("one")).unwrap(), store.place_hold(&numbered(0), &declared("two")).unwrap());
    store.lift_hold(&first, &declared("one is settled"), |_| Ok(())).unwrap();
    assert!(is_held(&store, &numbered(0)));
    assert!(refusal(store.lift_hold(&first, &declared("again"), |_| Ok(()))).contains("lifted before"));
    assert!(matches!(store.lift_hold(&numbered(0), &declared("no hold"), |_| Ok(())), Err(Error::NotFound(_))));
    // What must be written elsewhere first and is not: the hold stays.
    assert!(store.lift_hold(&second, &declared("two"), |_| Err(Error::Storage("the disk is full".into()))).is_err());
    assert!(is_held(&store, &numbered(0)));
    let history = store.life(&numbered(0)).unwrap()["hold_history"].clone();
    let events: Vec<_> = history.as_array().unwrap().iter().map(|event| (event["event"].as_str().unwrap(), event["why"].as_str().unwrap(), event["by"].as_str().unwrap())).collect();
    assert_eq!(events, [("placed", "one", "A. Person"), ("placed", "two", "A. Person"), ("lifted", "one is settled", "A. Person")]);
    assert!(history[0]["at"].is_string());
    for (by, why) in [("", "why"), ("who", " ")] {
        assert!(store.place_hold(&numbered(0), &Declaration { by: by.into(), why: why.into() }).is_err());
    }
    assert!(matches!(store.place_hold(TAKE, &declared("unknown")), Err(Error::NotFound(_))));
}

/// Nothing that a person or a part of the Tap can do to the values takes a hold away or makes it cover less.
#[test]
fn no_edit_makes_a_hold_smaller() {
    let folder = Folder::new("hold-edits");
    let store = family(&folder);
    let free = relate(&store, &numbered(8), "references", &numbered(9));
    let relation = store.asset(&numbered(2)).unwrap()["entries"]["relations"][0]["entry_id"].as_i64().unwrap();
    store.place_hold(&numbered(0), &declared("a claim")).unwrap();
    let event = store.asset(&numbered(0)).unwrap()["entries"]["holds"][0]["entry_id"].as_i64().unwrap();
    let system = Edit::by_system(Source::of("import"));
    for edit in [&operator(), &system] {
        assert!(refusal(store.remove(&numbered(2), relation, edit)).contains("legal hold"));
        assert!(refusal(store.change(&numbered(2), relation, &json!({"relation": "isRelatedTo", "target": {"asset": numbered(1)}}), edit)).contains("legal hold"));
        assert!(store.remove(&numbered(0), event, edit).is_err() && store.change(&numbered(0), event, &json!({}), edit).is_err());
    }
    // The page has no way of its own to write a hold, and the database itself refuses to forget one.
    let lifted = json!({"hold": store.active_holds().unwrap()[0]["hold"], "event": "lifted", "why": "x"});
    assert!(refusal(store.add(&numbered(0), "holds", &lifted, &operator())).contains("rights tier"));
    assert!(refusal(store.add(&numbered(1), "holds", &lifted, &system)).contains("has no hold"), "through another asset");
    for sql in ["DELETE FROM entry", "DELETE FROM hold_event", "UPDATE hold_event SET event = 'lifted'"] {
        assert!(store.write(|transaction| Ok(transaction.execute(sql, [])?)).is_err(), "{sql}");
    }
    store.remove(&numbered(8), free, &operator()).unwrap();
    assert_eq!(held(&store), [0, 1, 2, 3, 4, 6, 7]);
}

#[test]
fn a_file_is_asked_for_by_its_uuid_its_source_and_its_place() {
    let folder = Folder::new("hold-questions");
    let store = folder.store();
    let (take, export) = (folder.0.join("take.wav"), folder.0.join("export.wav"));
    write_wave(&take, TAKE, None, &[1; 30], &[]);
    write_wave(&export, EXPORT, Some("export"), &[1; 30], &[]);
    store.register_file(&take).unwrap();
    let ask = |uuid: Option<&str>, source: Option<&str>, path: Option<&Path>| {
        store.why_held(&Question { uuid: uuid.map(String::from), source: source.map(String::from), path: path.map(|path| path.to_str().unwrap().into()) })
    };
    assert_eq!(ask(None, None, None).unwrap(), None, "no hold at all");
    store.place_hold(TAKE, &declared("a claim")).unwrap();
    assert!(ask(None, None, None).unwrap().unwrap().contains("does not say which asset"));
    assert!(ask(Some("take"), None, None).is_err(), "no UUID");
    assert_eq!(ask(Some(EXPORT), None, None).unwrap(), None, "the catalogue does not know what it was made from");
    assert!(ask(Some(EXPORT), Some(TAKE), None).unwrap().unwrap().contains("belongs to"));
    assert!(ask(Some(EXPORT), None, Some(&take)).unwrap().is_some(), "a held file is at this place");
    #[cfg(unix)]
    {
        let link = folder.0.join("link.wav");
        std::os::unix::fs::symlink(&take, &link).unwrap();
        assert!(ask(Some(EXPORT), None, Some(&link)).unwrap().is_some());
    }
    // Once it is registered, its file says what it was made from, also when the relation was removed before the hold.
    store.register_file(&export).unwrap();
    assert!(ask(Some(EXPORT), None, None).unwrap().is_some());
    store.write(|transaction| Ok(transaction.execute("DELETE FROM entry WHERE data_type = 'relations'", [])?)).unwrap();
    assert!(ask(Some(EXPORT), None, None).unwrap().is_some());
}

#[test]
fn a_lineage_with_no_end_in_reach_counts_as_held() {
    let folder = Folder::new("hold-long");
    let store = family(&folder);
    store.place_hold(&numbered(9), &declared("elsewhere")).unwrap();
    store.read(|transaction| {
        let covering = covering_within(transaction, &numbered(0), &[], 3)?;
        assert!(covering.holds.is_empty() && covering.is_held() && covering.reason("it").unwrap().contains("too large"));
        assert!(!covering_within(transaction, &numbered(0), &[], 100)?.is_held());
        Ok(())
    }).unwrap();
}

/// The write-back replaces a file: it asks in the transaction of the rename.
#[test]
fn an_export_that_is_held_or_archived_is_not_written_and_is_written_afterwards() {
    let folder = Folder::new("hold-write-back");
    let store = folder.store();
    let path = folder.0.join("export.wav");
    write_wave(&path, EXPORT, Some("export"), &[1; 30], &[]);
    store.register_file(&path).unwrap();
    store.set_profile("all", &["titles".into()]).unwrap();
    store.set_file_profile(path.to_str().unwrap(), Some("all")).unwrap();
    let before = std::fs::read(&path).unwrap();
    // The worker had the job, and had asked, when the hold came: the source of the export is held.
    store.add(EXPORT, "titles", &crate::tests::main_title("en", "One"), &operator()).unwrap();
    let job = store.claim().unwrap().unwrap();
    store.register_asset(TAKE).unwrap();
    let hold = store.place_hold(TAKE, &declared("a claim")).unwrap();
    assert!(refusal(store.write_file(&job)).contains("legal hold"));
    assert!(refusal(store.write(|transaction| crate::write_back::check_claim(transaction, &job))).contains("legal hold"), "also at the last moment");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().ends_with("write-back")).count(), 0);
    store.retry_write_back(path.to_str().unwrap()).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "refused");
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    store.set_state(EXPORT, State::Archived, &declared("done")).unwrap();
    let outcome = store.run_write_back().unwrap().unwrap();
    assert!(outcome.state == "refused" && outcome.message.unwrap().contains("archived"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    store.set_state(EXPORT, State::Ingested, &declared("one more change")).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert_ne!(std::fs::read(&path).unwrap(), before);
}
