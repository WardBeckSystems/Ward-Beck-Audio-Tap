// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Two editors of the metadata of one asset lose no change (WardBeckSystems/WBSps.ca-Site-building-tools#152).
//!
//! Each editor names the revision of the asset that it read (`Edit::revision`). An edit on an older state is a conflict
//! and writes nothing: the editor reads the asset again, sees the change of the other one, and decides again. So the value
//! of one editor is never replaced by an edit that was made without seeing it.

use super::*;
use crate::Error;
use std::path::Path;

/// How many changes each editor makes in the test with two threads.
const CHANGES: usize = 40;

fn title_of(store: &Store, entry: i64) -> String {
    let asset = store.asset(TAKE).unwrap();
    let titles = asset["entries"]["titles"].as_array().unwrap();
    let value = &titles.iter().find(|title| title["entry_id"] == entry).unwrap()["value"];
    value["texts"][0]["text"].as_str().unwrap().to_string()
}

fn revision_of(store: &Store) -> i64 {
    store.asset(TAKE).unwrap()["revision"].as_i64().unwrap()
}

fn at(revision: i64) -> Edit {
    Edit { revision: Some(revision), ..operator() }
}

#[test]
fn two_editors_of_one_value_lose_no_change() {
    let folder = Folder::new("two-editors-one-value");
    let (first, second) = (folder.store(), folder.store());
    first.register_asset(TAKE).unwrap();
    let asset = first.add(TAKE, "titles", &main_title("en", "Harbour"), &at(0)).unwrap();
    let entry = asset["entries"]["titles"][0]["entry_id"].as_i64().unwrap();
    // Both read the asset at the same revision, and both change the same title.
    let read = revision_of(&second);
    assert_eq!(read, revision_of(&first));
    first.change(TAKE, entry, &main_title("en", "Harbour at night"), &at(read)).unwrap();
    let refused = second.change(TAKE, entry, &main_title("en", "Harbor"), &at(read));
    assert!(matches!(&refused, Err(Error::Conflict(reason)) if reason.contains("somebody changed the asset")), "{refused:?}");
    // The refused edit wrote nothing, and a removal on the old state is refused as well.
    assert_eq!((title_of(&second, entry), revision_of(&second)), ("Harbour at night".to_string(), read + 1));
    assert!(matches!(second.remove(TAKE, entry, &at(read)), Err(Error::Conflict(_))));
    assert_eq!(title_of(&first, entry), "Harbour at night");
    // The second editor reads again, sees the change of the first, and its own change is then made on it.
    let seen = revision_of(&second);
    second.change(TAKE, entry, &main_title("en", "Harbour at night, take 2"), &at(seen)).unwrap();
    assert_eq!((title_of(&first, entry), revision_of(&first)), ("Harbour at night, take 2".to_string(), read + 2));
}

/// One editor in its own connection: it adds a title of its own, then changes it `CHANGES` times, each time on the revision
/// that it read. After a conflict it reads again. Gives how many conflicts it met.
fn edit_as(path: &Path, name: &str) -> usize {
    let store = loop {
        match Store::open(path) {
            Ok(store) => break store,
            Err(Error::Busy) => {}
            Err(error) => panic!("{error}"),
        }
    };
    let mut conflicts = 0;
    // Tries one edit until it is made on the state that was read.
    let mut made = |edit: &dyn Fn(&Store, i64) -> crate::Result<Value>| loop {
        let read = revision_of(&store);
        match edit(&store, read) {
            Ok(asset) => {
                assert_eq!(asset["revision"], read + 1, "an edit was made on a state that the editor did not read");
                break asset;
            }
            Err(Error::Conflict(_)) => conflicts += 1,
            Err(Error::Busy) => {}
            Err(error) => panic!("{error}"),
        }
    };
    let asset = made(&|store, read| store.add(TAKE, "titles", &main_title("en", &format!("{name} 0")), &at(read)));
    let own = |title: &&Value| title["value"]["texts"][0]["text"] == format!("{name} 0");
    let entry = asset["entries"]["titles"].as_array().unwrap().iter().find(own).unwrap()["entry_id"].as_i64().unwrap();
    for number in 1..=CHANGES {
        made(&|store, read| store.change(TAKE, entry, &main_title("en", &format!("{name} {number}")), &at(read)));
    }
    conflicts
}

#[test]
fn two_editors_at_the_same_time_lose_no_change() {
    let folder = Folder::new("two-editors-at-once");
    folder.store().register_asset(TAKE).unwrap();
    let path = folder.database();
    let conflicts: usize = std::thread::scope(|scope| {
        let editors = [scope.spawn(|| edit_as(&path, "left")), scope.spawn(|| edit_as(&path, "right"))];
        editors.into_iter().map(|editor| editor.join().unwrap()).sum()
    });
    let store = folder.store();
    let asset = store.asset(TAKE).unwrap();
    // Every edit that was made counts one revision, and each of them was made on the revision before it: none is missing.
    assert_eq!(asset["revision"], 2 * (CHANGES + 1));
    let mut titles: Vec<&str> = asset["entries"]["titles"].as_array().unwrap().iter().map(|title| title["value"]["texts"][0]["text"].as_str().unwrap()).collect();
    titles.sort_unstable();
    assert_eq!(titles, [format!("left {CHANGES}"), format!("right {CHANGES}")]);
    // The search has the last value of each editor and none of the older ones.
    assert_eq!((found(&store, "left").len(), found(&store, "right").len()), (1, 1));
    println!("two editors met {conflicts} conflicts, and each read again");
}
