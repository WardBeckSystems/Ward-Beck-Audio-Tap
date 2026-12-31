// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of what a bad source affects (WardBeckSystems/WBSps.ca-Site-building-tools#150), with loops and with a very large graph.

use crate::lineage::MOST_STEPS;
use crate::tests::{operator, write_wave, Folder, EXPORT, TAKE};
use crate::{Error, Result, Store};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const STEM: &str = "019b7212-0000-7000-8000-000000000012";
const OTHER_STEM: &str = "019b7212-0000-7000-8000-000000000013";
const MIX: &str = "019b7212-0000-7000-8000-000000000014";
const ALBUM: &str = "019b7212-0000-7000-8000-000000000015";
const SMALL_COPY: &str = "019b7212-0000-7000-8000-000000000016";

fn relate(store: &Store, asset: &str, relation: &str, target: &str) -> Result<Value> {
    store.register_asset(asset).unwrap();
    store.add(asset, "relations", &json!({"relation": relation, "target": {"asset": target}}), &operator())
}

fn affected(store: &Store, sources: &[&str]) -> Value {
    store.affected(&sources.iter().map(|source| source.to_string()).collect::<Vec<_>>(), 0, 100).unwrap()
}

fn uuids(answer: &Value) -> Vec<&str> {
    answer["affected"].as_array().unwrap().iter().map(|asset| asset["uuid"].as_str().unwrap()).collect()
}

/// The "done when" of the issue: every file that was made from the source, over many steps, with its place.
#[test]
fn a_bad_source_lists_every_file_that_has_its_audio() {
    let folder = Folder::new("affected");
    let store = folder.store();
    let export = folder.0.join("edit.wav");
    write_wave(&export, EXPORT, Some("export"), &[2; 6], &[]);
    store.register_file(&export).unwrap();
    relate(&store, STEM, "isDerivedFrom", EXPORT).unwrap();
    relate(&store, STEM, "isPartOf", MIX).unwrap();
    relate(&store, MIX, "hasPart", OTHER_STEM).unwrap();
    relate(&store, MIX, "isMemberOf", ALBUM).unwrap();
    relate(&store, MIX, "references", ALBUM).unwrap();
    relate(&store, SMALL_COPY, "isFormatOf", MIX).unwrap();
    let answer = affected(&store, &[TAKE]);
    assert_eq!((uuids(&answer), &answer["count"], &answer["complete"]), (vec![EXPORT, STEM, MIX, SMALL_COPY], &json!(4), &json!(true)));
    assert_eq!(answer["affected"][0], json!({"uuid": EXPORT, "steps": 1, "source": TAKE, "through": {"asset": TAKE, "relation": "isDerivedFrom"}, "in_catalogue": true, "files": [export]}));
    assert_eq!(answer["affected"][2]["through"], json!({"asset": STEM, "relation": "isPartOf"}));
    // Two sources: each asset is there once, with the nearest one.
    let answer = affected(&store, &[TAKE, OTHER_STEM, TAKE]);
    assert_eq!(answer["affected"].as_array().unwrap().iter().map(|asset| (asset["uuid"].as_str().unwrap(), asset["source"].as_str().unwrap())).collect::<Vec<_>>(), [(EXPORT, TAKE), (MIX, OTHER_STEM), (STEM, TAKE), (SMALL_COPY, OTHER_STEM)]);
    assert_eq!(uuids(&affected(&store, &[ALBUM])), Vec::<&str>::new());
    assert_eq!(affected(&store, &[])["count"], 0);
    // In parts.
    assert_eq!(uuids(&store.affected(&[TAKE.into()], 1, 2).unwrap()), [STEM, MIX]);
    let cut = store.affected_within(&[TAKE.into()], 0, 100, 2).unwrap();
    assert_eq!((uuids(&cut), &cut["complete"]), (vec![EXPORT, STEM], &json!(false)));
    assert_eq!(store.affected_within(&[TAKE.into()], 0, 100, 4).unwrap()["complete"], true);
    assert!(matches!(store.affected(&["take".into()], 0, 100), Err(Error::Refused(_))));
    assert!(matches!(store.affected(&[TAKE.into()], 0, 0), Err(Error::Refused(_))));
}

/// A stem is a part of the mix that is derived from it, and formats can loop. A damaged database can have a loop in one family too.
#[test]
fn loops_end() {
    let folder = Folder::new("affected-loops");
    let store = folder.store();
    relate(&store, MIX, "isDerivedFrom", STEM).unwrap();
    relate(&store, STEM, "isPartOf", MIX).unwrap();
    relate(&store, SMALL_COPY, "isFormatOf", MIX).unwrap();
    relate(&store, MIX, "isFormatOf", SMALL_COPY).unwrap();
    assert_eq!(uuids(&affected(&store, &[STEM])), [MIX, SMALL_COPY]);
    assert_eq!(uuids(&affected(&store, &[MIX])), [SMALL_COPY], "the stem is not made from the mix");
    relate(&store, EXPORT, "isDerivedFrom", MIX).unwrap();
    relate(&store, STEM, "isVersionOf", TAKE).unwrap();
    store.connection().execute("UPDATE relation SET target_uuid = ?1 WHERE target_uuid = ?2", [EXPORT, TAKE]).unwrap();
    assert_eq!(uuids(&affected(&store, &[STEM])), [MIX, SMALL_COPY, EXPORT]);
    let lineage = store.lineage(STEM).unwrap();
    assert_eq!((lineage["ancestors"].as_array().unwrap().len(), lineage["descendants"].as_array().unwrap().len(), &lineage["complete"]), (2, 2, &json!(true)));
}

/// Gives the UUID (Universally Unique Identifier) of a numbered asset.
fn numbered(number: usize) -> String {
    format!("019b7212-0000-7000-8000-{number:012x}")
}

/// Puts `count` assets into the database, each one derived from the one that `parent` names.
fn fill(store: &Store, count: usize, parent: impl Fn(usize) -> usize) {
    let mut connection = store.connection();
    let transaction = connection.transaction().unwrap();
    transaction.execute("INSERT INTO value_source (kind) VALUES ('import')", []).unwrap();
    let source = transaction.last_insert_rowid();
    for number in 1..=count {
        transaction.prepare("INSERT INTO asset (uuid, role, registered_at, changed_at) VALUES (?1, 'archived', '', '')").unwrap().execute([numbered(number)]).unwrap();
        transaction.prepare("INSERT INTO entry (asset_uuid, data_type, position, source_id, changed_at) VALUES (?1, 'relations', 1, ?2, '')").unwrap().execute((numbered(number), source)).unwrap();
        let entry = transaction.last_insert_rowid();
        transaction.prepare("INSERT INTO relation (entry_id, name, target_uuid) VALUES (?1, 'isDerivedFrom', ?2)").unwrap().execute((entry, numbered(parent(number)))).unwrap();
    }
    transaction.commit().unwrap();
}

/// One chain, one source with very many children, and a tree. A slow walk would hold up every other request.
#[test]
fn a_very_large_graph_is_walked_in_a_moment() {
    let count = 50_000;
    let shapes: [(&str, fn(usize) -> usize); 3] = [("chain", |number| number - 1), ("fan", |_| 0), ("tree", |number| (number - 1) / 2)];
    for (name, parent) in shapes {
        let folder = Folder::new(&format!("affected-large-{name}"));
        let store = folder.store();
        fill(&store, count, parent);
        let started = Instant::now();
        let answer = store.affected(&[numbered(0)], 0, 100_000).unwrap();
        let took = started.elapsed();
        assert_eq!((&answer["count"], &answer["complete"], uuids(&answer).len()), (&json!(count), &json!(true), 10_000), "{name}");
        let lineage = store.lineage(&numbered(0)).unwrap();
        assert_eq!((lineage["descendants"].as_array().unwrap().len(), lineage["relations"].as_array().unwrap().len() <= MOST_STEPS, &lineage["complete"]), (MOST_STEPS, true, &json!(false)), "{name}");
        assert_eq!(store.lineage(&numbered(9)).unwrap()["complete"], name != "chain", "{name}");
        // Far above what it takes, so that a busy computer does not fail the test.
        assert!(took < Duration::from_secs(20), "{name}: {took:?}");
        println!("{name}: {count} assets in {took:?}");
    }
}
