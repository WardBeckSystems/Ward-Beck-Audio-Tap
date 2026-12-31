// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the proposals.

use super::*;
use crate::tests::{main_title, operator, Folder};
use crate::{Edit, Source};

fn uuid(number: u32) -> String {
    format!("019b7212-0000-7000-8000-0000000001{number:02}")
}

/// Registers an asset with the form of its file: (samples, samples of the day).
fn register(store: &Store, number: u32, form: Option<(i64, i64)>) {
    store.register_asset(&uuid(number)).unwrap();
    if let Some((samples, start)) = form {
        let on_line = |units: i64| json!({"units": units, "rate": 48_000});
        let form = json!({"audio": {"name": "PCM", "sampling_rate": 48_000, "channels": 2}, "duration": on_line(samples), "start": on_line(start)});
        store.add(&uuid(number), "formats", &form, &Edit::by_system(Source::of("file"))).unwrap();
    }
}

fn derive(store: &Store, asset: u32, source: u32) {
    store.add(&uuid(asset), "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": uuid(source)}}), &operator()).unwrap();
}

/// Gives the members and the kinds of reasons of each proposal.
fn told(answer: &Value) -> Vec<(Vec<String>, Vec<&str>)> {
    let texts = |list: &Value, key: &str| -> Vec<String> {
        let mut texts: Vec<String> = list.as_array().unwrap().iter().map(|item| item[key].as_str().unwrap().to_string()).collect();
        texts.sort();
        texts
    };
    let reasons = |proposal: &'_ Value| ["lineage", "source", "timecode"].into_iter().filter(|kind| proposal["reasons"].as_array().unwrap().iter().any(|reason| reason["reason"] == *kind)).collect();
    answer["proposals"].as_array().unwrap().iter().map(|proposal| (texts(&proposal["members"], "uuid"), reasons(proposal))).collect()
}

#[test]
fn a_title_alone_never_groups() {
    let folder = Folder::new("proposals-title");
    let store = folder.store();
    for number in [1, 2] {
        // The same title, the same length, and the timecode that a program writes when it has none.
        register(&store, number, Some((96_000, 0)));
        store.add(&uuid(number), "titles", &main_title("en", "Winter song"), &operator()).unwrap();
    }
    // The same start with another length, and the same length with another start.
    register(&store, 3, Some((96_000, 480)));
    register(&store, 4, Some((96_001, 480)));
    register(&store, 5, Some((96_000, 481)));
    assert_eq!(store.stack_proposals(None, 0, 50).unwrap(), json!({"count": 0, "proposals": []}));
}

#[test]
fn each_proposal_has_its_reasons_and_a_person_accepts_it() {
    let folder = Folder::new("proposals");
    let store = folder.store();
    // A mix from a take; a stem at the timecode of the mix.
    register(&store, 1, None);
    register(&store, 2, Some((96_000, 48_000)));
    register(&store, 3, Some((96_000, 48_000)));
    derive(&store, 2, 1);
    // Two files of one lost source.
    register(&store, 4, None);
    register(&store, 5, None);
    store.connection().execute("UPDATE asset SET source_uuid = ?1 WHERE uuid IN (?2, ?3)", (uuid(9), uuid(4), uuid(5))).unwrap();
    // One file of another lost source has nobody beside it.
    register(&store, 6, None);
    derive(&store, 6, 8);
    let answer = store.stack_proposals(None, 0, 50).unwrap();
    assert_eq!(told(&answer), [(vec![uuid(1), uuid(2), uuid(3)], vec!["lineage", "timecode"]), (vec![uuid(4), uuid(5)], vec!["source"])]);
    let timecode = json!({"reason": "timecode", "samples_of_day": 48_000, "samples": 96_000, "sample_rate": 48_000, "assets": [uuid(2), uuid(3)]});
    assert!(answer["proposals"][0]["reasons"].as_array().unwrap().contains(&timecode), "{answer}");
    assert_eq!(answer["proposals"][1]["reasons"], json!([{"reason": "source", "source": uuid(9), "assets": [uuid(4), uuid(5)]}]));
    assert_eq!(store.stacks(0, 9).unwrap(), json!([]), "nothing is made by itself");
    assert_eq!((store.stack_proposals(None, 1, 50).unwrap()["proposals"].as_array().unwrap().len(), store.stack_proposals(None, 0, 0).unwrap()["count"].clone()), (1, json!(2)));
    // For one recording.
    assert_eq!(told(&store.stack_proposals(Some(&uuid(3)), 0, 50).unwrap())[0].0.len(), 3);
    assert_eq!(store.stack_proposals(Some(&uuid(6)), 0, 50).unwrap()["count"], 0);
    assert!(store.stack_proposals(Some(&uuid(9)), 0, 50).is_err());

    // A person takes two of the three: the third is still proposed, for that stack.
    let accept = |members: &[u32], stack: Option<&str>| {
        let members: Vec<Value> = members.iter().map(|number| json!({"uuid": uuid(*number), "role": "take"})).collect();
        store.save_stack(&serde_json::from_value(json!({"uuid": stack, "members": members})).unwrap(), &operator()).unwrap()["uuid"].as_str().unwrap().to_string()
    };
    let stack = accept(&[1, 2], None);
    let answer = store.stack_proposals(Some(&uuid(3)), 0, 50).unwrap();
    let stacks: Vec<&Value> = answer["proposals"][0]["members"].as_array().unwrap().iter().map(|member| &member["stack"]).collect();
    assert_eq!(stacks.iter().filter(|known| ***known == json!(stack)).count(), 2);
    assert_eq!(stacks.iter().filter(|known| known.is_null()).count(), 1);
    // All of them, and the proposal is gone. The stack itself makes no new one with what else is in it.
    accept(&[1, 2, 3, 6], Some(&stack));
    assert_eq!(told(&store.stack_proposals(None, 0, 50).unwrap()), [(vec![uuid(4), uuid(5)], vec!["source"])]);
}
