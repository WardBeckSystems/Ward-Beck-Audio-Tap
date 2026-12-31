// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A correction goes down the lineage (WardBeckSystems/WBSps.ca-Site-building-tools#162).

use super::*;
use crate::types::DATA_TYPES;
use crate::{Correction, Error, Source};
use std::time::Instant;

const EDIT: &str = "019b7212-0000-7000-8000-000000000021";
const MIX: &str = "019b7212-0000-7000-8000-000000000022";
const SMALL_COPY: &str = "019b7212-0000-7000-8000-000000000023";
const OTHER_TAKE: &str = "019b7212-0000-7000-8000-000000000024";
const LOST: &str = "019b7212-0000-7000-8000-000000000025";

fn made_from(store: &Store, asset: &str, source: &str) {
    store.register_asset(asset).unwrap();
    store.add(asset, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": source}}), &operator()).unwrap();
}

/// Makes the take, an edit of it, a mix of the edit, and a small copy of the mix.
fn chain(name: &str) -> (Folder, Store) {
    let folder = Folder::new(name);
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for (asset, source) in [(EDIT, TAKE), (MIX, EDIT), (SMALL_COPY, MIX)] {
        made_from(&store, asset, source);
    }
    (folder, store)
}

fn correction<'text>(uuid: &'text str, data_type: &'text str) -> Correction<'text> {
    Correction { uuid, data_type, with_delivered: false }
}

fn preview(store: &Store, correction: Correction) -> Value {
    store.preview(correction, 0, 1000).unwrap()
}

/// Does what the preview shows. Gives the preview.
fn propagate_as(store: &Store, correction: Correction, edit: &Edit) -> Value {
    let preview = preview(store, correction);
    let done = store.propagate(correction, preview["plan"].as_str().unwrap(), edit).unwrap();
    assert_eq!((&done["changed"], &done["files"]), (&preview["count"], &preview["files"]));
    preview
}

fn propagate(store: &Store, uuid: &str, data_type: &str) -> Value {
    propagate_as(store, correction(uuid, data_type), &operator())
}

fn titles(store: &Store, uuid: &str) -> Vec<String> {
    values_of(&store.asset(uuid).unwrap(), "titles").iter().map(|title| title["texts"][0]["text"].as_str().unwrap().to_string()).collect()
}

fn entry_of(store: &Store, uuid: &str, data_type: &str, place: usize) -> i64 {
    store.asset(uuid).unwrap()["entries"][data_type][place]["entry_id"].as_i64().unwrap()
}

/// Puts another title in the place of the first one.
fn correct_title(store: &Store, uuid: &str, text: &str) {
    store.change(uuid, entry_of(store, uuid, "titles", 0), &main_title("en", text), &operator()).unwrap();
}

/// Gives (asset, reason) of everything that stays.
fn unchanged(preview: &Value) -> Vec<(&str, &str)> {
    preview["unchanged"].as_array().unwrap().iter().map(|item| (item["uuid"].as_str().unwrap(), item["reason"].as_str().unwrap())).collect()
}

fn changing(preview: &Value) -> Vec<&str> {
    preview["changes"].as_array().unwrap().iter().map(|item| item["uuid"].as_str().unwrap()).collect()
}

fn inheritance(store: &Store, uuid: &str, data_type: &str) -> Value {
    let asset = store.asset(uuid).unwrap();
    let fields: Vec<&Value> = asset["inheritance"].as_array().unwrap().iter().filter(|field| field["data_type"] == data_type).collect();
    json!(fields)
}

/// The "done when" of the issue.
#[test]
fn one_correction_updates_all_children_and_no_local_field() {
    let (_folder, store) = chain("propagation");
    store.add(TAKE, "titles", &main_title("en", "Wintr"), &Edit { source: Source { name: Some("A. Person".into()), ..Source::of("operator") }, ..operator() }).unwrap();
    store.add(MIX, "titles", &main_title("en", "The mix has its own"), &operator()).unwrap();
    store.add(SMALL_COPY, "titles", &json!({"kind": "alternative", "texts": [{"text": "Its own nickname"}]}), &operator()).unwrap();
    // The lineage also ends when it is a loop, and the origin is not its own descendant.
    store.connection().execute("INSERT INTO entry (asset_uuid, data_type, position, source_id, changed_at) VALUES (?1, 'relations', 9, 1, 'now')", [TAKE]).unwrap();
    store.connection().execute("INSERT INTO relation (entry_id, name, target_uuid) VALUES (last_insert_rowid(), 'isDerivedFrom', ?1)", [SMALL_COPY]).unwrap();
    let first = propagate(&store, TAKE, "titles");
    assert_eq!((changing(&first), unchanged(&first)), (vec![EDIT, SMALL_COPY], vec![(MIX, "local")]));
    assert_eq!(first["changes"][0]["fields"], json!([{"kind": "main", "from": null, "changes": [{"action": "add", "entry_id": null, "old": null, "new": main_title("en", "Wintr")}]}]));
    assert_eq!((&first["changes"][1]["steps"], &first["changes"][1]["through"], &first["changes"][1]["made_from"]), (&json!(3), &json!({"asset": MIX, "relation": "isDerivedFrom"}), &json!([MIX])));
    assert_eq!(inheritance(&store, EDIT, "titles"), json!([{"data_type": "titles", "kind": "main", "state": "inherited", "from": TAKE}]));
    assert_eq!(inheritance(&store, SMALL_COPY, "titles")[0]["state"], "local", "its nickname");
    assert_eq!(store.asset(EDIT).unwrap()["entries"]["titles"][0]["source"], json!({"kind": "operator", "name": "A. Person"}), "the source is that of the origin");
    assert_eq!(found(&store, "wintr").len(), 3);
    // A note of the file stays with its value, over a correction.
    let mut with_note = main_title("en", "Wintr");
    with_note["note"] = json!("fades early");
    store.change(EDIT, entry_of(&store, EDIT, "titles", 0), &with_note, &operator()).unwrap();
    assert_eq!(inheritance(&store, EDIT, "titles")[0]["state"], "inherited");
    let mut right = main_title("en", "Winter");
    right["note"] = json!("of the take only");
    store.change(TAKE, entry_of(&store, TAKE, "titles", 0), &right, &operator()).unwrap();
    let before = store.asset(EDIT).unwrap();
    let second = propagate(&store, TAKE, "titles");
    let mut expected = main_title("en", "Winter");
    expected["note"] = json!("fades early");
    assert_eq!(second["changes"][0]["fields"][0]["changes"], json!([{"action": "change", "entry_id": before["entries"]["titles"][0]["entry_id"], "old": with_note, "new": expected}]));
    assert_eq!(values_of(&store.asset(EDIT).unwrap(), "titles"), [expected]);
    assert_eq!((titles(&store, MIX), titles(&store, SMALL_COPY)), (vec!["The mix has its own".to_string()], vec!["Its own nickname".to_string(), "Winter".into()]));
    assert_eq!(store.asset(EDIT).unwrap()["revision"].as_i64().unwrap(), before["revision"].as_i64().unwrap() + 1);
    assert!(found(&store, "wintr").is_empty());
    // Again: nothing to do, and nothing done.
    let again = propagate(&store, TAKE, "titles");
    assert_eq!((&again["count"], unchanged(&again)), (&json!(0), vec![(EDIT, "same"), (MIX, "local"), (SMALL_COPY, "same")]));
}

#[test]
fn a_correction_adds_removes_and_orders_as_the_origin_has_it() {
    let (_folder, store) = chain("propagation-list");
    let person = |name: &str| json!({"kind": "contributor", "party": {"who": "person", "names": [{"text": name}], "roles": [{"label": "singer"}]}});
    let names = |uuid: &str| values_of(&store.asset(uuid).unwrap(), "people").iter().map(|person| person["party"]["names"][0]["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    for name in ["Anna", "Bert", "Cora"] {
        store.add(TAKE, "people", &person(name), &operator()).unwrap();
    }
    propagate(&store, TAKE, "people");
    assert_eq!(names(EDIT), ["Anna", "Bert", "Cora"]);
    store.remove(TAKE, entry_of(&store, TAKE, "people", 0), &operator()).unwrap();
    store.change(TAKE, entry_of(&store, TAKE, "people", 1), &person("Clara"), &operator()).unwrap();
    store.add(TAKE, "people", &person("Dora"), &operator()).unwrap();
    propagate(&store, TAKE, "people");
    for asset in [EDIT, MIX, SMALL_COPY] {
        assert_eq!(names(asset), ["Bert", "Clara", "Dora"]);
    }
    // The origin has none any more: the copies go, and the field is open again.
    for _ in 0..3 {
        store.remove(TAKE, entry_of(&store, TAKE, "people", 0), &operator()).unwrap();
    }
    let preview = propagate(&store, TAKE, "people");
    assert_eq!(preview["changes"][0]["fields"][0]["changes"].as_array().unwrap().len(), 3);
    assert_eq!((names(MIX), inheritance(&store, MIX, "people")), (vec![], json!([])));
    assert_eq!(propagate(&store, TAKE, "people")["count"], 0);
}

#[test]
fn an_edit_of_an_inherited_field_makes_it_local_and_a_person_can_say_so_too() {
    let (_folder, store) = chain("propagation-local");
    let nickname = |text: &str| json!({"kind": "alternative", "texts": [{"text": text}]});
    store.add(TAKE, "titles", &main_title("en", "Wintr"), &operator()).unwrap();
    store.add(TAKE, "titles", &nickname("Cold"), &operator()).unwrap();
    propagate(&store, TAKE, "titles");
    // One is changed, one is removed, and one gets another value.
    correct_title(&store, EDIT, "Its own");
    store.remove(MIX, entry_of(&store, MIX, "titles", 0), &operator()).unwrap();
    store.add(SMALL_COPY, "titles", &main_title("fr", "Hiver"), &operator()).unwrap();
    correct_title(&store, TAKE, "Winter");
    store.change(TAKE, entry_of(&store, TAKE, "titles", 1), &nickname("Frost"), &operator()).unwrap();
    let preview = propagate(&store, TAKE, "titles");
    let declared = |item: &Value| item["reason"] == "declared_local" && item["kind"] == "main";
    assert!(preview["unchanged"].as_array().unwrap().iter().filter(|item| declared(item)).count() == 3 && preview["unchanged_count"] == 3, "{preview}");
    assert_eq!(titles(&store, EDIT), ["Its own", "Frost"], "the other kind is inherited all the same");
    assert_eq!(titles(&store, MIX), ["Frost"], "a removed value does not come back");
    assert_eq!(titles(&store, SMALL_COPY), ["Wintr", "Frost", "Hiver"]);
    // A person opens the fields again. The values stay until the next correction.
    for asset in [EDIT, MIX, SMALL_COPY] {
        store.set_inheritance(asset, "titles", Some("main"), false, &operator()).unwrap();
    }
    assert_eq!(titles(&store, EDIT), ["Its own", "Frost"]);
    propagate(&store, TAKE, "titles");
    assert_eq!((titles(&store, EDIT), titles(&store, SMALL_COPY)), (vec!["Winter".to_string(), "Frost".into()], vec!["Winter".to_string(), "Frost".into()]));
    assert_eq!(titles(&store, MIX).len(), 2);
    // And closes one that is empty.
    let revision = store.set_inheritance(EDIT, "subjects", Some("subject"), true, &operator()).unwrap()["revision"].clone();
    assert_eq!(store.set_inheritance(EDIT, "subjects", Some("subject"), true, &operator()).unwrap()["revision"], revision, "it was so already");
    store.add(TAKE, "subjects", &json!({"kind": "subject", "texts": [{"text": "weather"}]}), &operator()).unwrap();
    assert_eq!(unchanged(&propagate(&store, TAKE, "subjects")), [(EDIT, "declared_local")]);
    // What is of its own file is never inherited.
    for data_type in ["formats", "text_lines", "identifiers", "events", "relations", "publication_history"] {
        assert!(matches!(store.set_inheritance(EDIT, data_type, None, false, &operator()), Err(Error::Refused(reason)) if reason.contains("never inherited")));
        assert!(matches!(store.preview(correction(TAKE, data_type), 0, 10), Err(Error::Refused(reason)) if reason.contains("never inherited")));
    }
    for kind in [None, Some("mian")] {
        assert!(store.set_inheritance(EDIT, "titles", kind, true, &operator()).is_err_and(|error| error.to_string().contains("main, alternative")));
    }
    assert!(store.set_inheritance(EDIT, "coverage", Some("main"), true, &operator()).is_err());
}

/// The kinds that a data type lists are those that its values can have.
#[test]
fn every_kind_that_can_be_inherited_is_one_of_its_data_type() {
    for data_type in DATA_TYPES {
        let has_kind = data_type.fields.iter().any(|field| field.name == "kind");
        let Some(kinds) = data_type.inherited else { continue };
        assert_eq!(has_kind, !kinds.is_empty(), "{}", data_type.name);
        for kind in kinds {
            let reason = (data_type.check)(&json!({"kind": kind})).err().map(|error| error.to_string()).unwrap_or_default();
            assert!(!reason.contains("unknown variant") && !reason.contains("kind is one of"), "{}: {reason}", data_type.name);
        }
        let reason = (data_type.check)(&if data_type.name == "types" { json!({"kind": "no such kind", "term": {"label": "x"}}) } else { json!({"kind": "no such kind"}) }).unwrap_err().to_string();
        assert!(kinds.iter().all(|kind| reason.contains(kind)), "{}: {reason} has to name every kind: {kinds:?}", data_type.name);
    }
}

#[test]
fn a_value_of_a_nearer_asset_or_of_another_source_stays() {
    let (_folder, store) = chain("propagation-sources");
    // The mix has two sources, and the other one gave it its title first.
    store.register_asset(OTHER_TAKE).unwrap();
    store.add(MIX, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": OTHER_TAKE}}), &operator()).unwrap();
    store.add(OTHER_TAKE, "titles", &main_title("en", "The other"), &operator()).unwrap();
    propagate(&store, OTHER_TAKE, "titles");
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    let first = propagate(&store, TAKE, "titles");
    assert_eq!((changing(&first), unchanged(&first)), (vec![EDIT], vec![(MIX, "inherited_from_another"), (SMALL_COPY, "inherited_from_another")]));
    assert_eq!(first["unchanged"][0]["from"], OTHER_TAKE);
    // The mix gets a title of its own and gives it to its copy: it is nearer than the other take, which stays away from then on.
    correct_title(&store, MIX, "The mix");
    assert_eq!(changing(&propagate(&store, MIX, "titles")), [SMALL_COPY]);
    correct_title(&store, OTHER_TAKE, "The other one");
    assert_eq!(unchanged(&propagate(&store, OTHER_TAKE, "titles")), [(MIX, "declared_local"), (SMALL_COPY, "inherited_from_another")]);
    assert_eq!(titles(&store, SMALL_COPY), ["The mix"]);
    // What an asset has from another one is corrected there.
    let seen = preview(&store, correction(EDIT, "titles"));
    assert_eq!((&seen["count"], &seen["not_passed_on"][0]), (&json!(0), &json!({"kind": "main", "reason": "inherited", "from": TAKE})));
}

/// The preview is still true when it is done, or nothing is.
#[test]
fn a_correction_is_refused_when_anything_changed_since_its_preview() {
    let (folder, store) = chain("propagation-stale");
    let export = folder.0.join("export.wav");
    write_wave(&export, EXPORT, Some("export"), &[1; 6], &[]);
    store.register_file(&export).unwrap();
    store.set_profile("all", &["titles".into()]).unwrap();
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    let steps: [(&str, &dyn Fn()); 8] = [
        ("the origin", &|| correct_title(&store, TAKE, "Winter!")),
        ("a descendant", &|| drop(store.add(EDIT, "titles", &main_title("en", "Its own"), &operator()).unwrap())),
        ("another data type of a descendant", &|| drop(store.add(MIX, "people", &json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Anna"}]}}), &operator()).unwrap())),
        ("a new descendant", &|| made_from(&store, OTHER_TAKE, TAKE)),
        ("a mark", &|| drop(store.set_inheritance(MIX, "titles", Some("main"), true, &operator()).unwrap())),
        ("a file that is written now", &|| store.set_file_profile(export.to_str().unwrap(), Some("all")).unwrap()),
        ("a hold", &|| drop(store.place_hold(SMALL_COPY, &declared("a claim")).unwrap())),
        ("a delivery", &|| drop(store.add(OTHER_TAKE, "publication_history", &json!({"event_id": "urn:example:1", "date": "2026-12-31", "channel": {"name": "Two"}}), &privileged("operator")).unwrap())),
    ];
    for (what, step) in steps {
        let seen = preview(&store, correction(TAKE, "titles"))["plan"].as_str().unwrap().to_string();
        step();
        assert!(matches!(store.propagate(correction(TAKE, "titles"), &seen, &operator()), Err(Error::Conflict(_))), "{what}");
        assert!(titles(&store, SMALL_COPY).is_empty() && titles(&store, EXPORT).is_empty(), "{what}");
    }
    // The plan of another question is not one of this question.
    let with_delivered = Correction { with_delivered: true, ..correction(TAKE, "titles") };
    let seen = preview(&store, with_delivered)["plan"].as_str().unwrap().to_string();
    assert!(matches!(store.propagate(correction(TAKE, "titles"), &seen, &operator()), Err(Error::Conflict(_))));
    let last = propagate(&store, TAKE, "titles");
    assert_eq!(changing(&last), [EXPORT]);
    let mut stays = unchanged(&last);
    stays.sort_unstable();
    assert_eq!(stays, [(EDIT, "held"), (MIX, "held"), (SMALL_COPY, "held"), (OTHER_TAKE, "delivered")], "a hold covers what the copy was made from");
    let hold = store.active_holds().unwrap()[0]["hold"].as_str().unwrap().to_string();
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    let after = propagate(&store, TAKE, "titles");
    assert_eq!(changing(&after), [SMALL_COPY]);
    let mut stays = unchanged(&after);
    stays.sort_unstable();
    assert_eq!(stays, [(EXPORT, "same"), (EDIT, "local"), (MIX, "declared_local"), (OTHER_TAKE, "delivered")]);
}

/// A failure at the last asset leaves the first one as it was.
#[test]
fn a_correction_is_done_as_a_whole_or_not_at_all() {
    let (_folder, store) = chain("propagation-whole");
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    store.connection().execute_batch(&format!("CREATE TRIGGER full BEFORE INSERT ON entry WHEN new.asset_uuid = '{SMALL_COPY}' BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;")).unwrap();
    let before = [EDIT, MIX, SMALL_COPY].map(|asset| store.asset(asset).unwrap());
    let seen = preview(&store, correction(TAKE, "titles"))["plan"].as_str().unwrap().to_string();
    assert!(store.propagate(correction(TAKE, "titles"), &seen, &operator()).is_err());
    assert_eq!([EDIT, MIX, SMALL_COPY].map(|asset| store.asset(asset).unwrap()), before);
}

/// Archived files are never written, and a delivered asset stays as a whole until a person asks for it.
#[test]
fn only_exports_that_were_not_delivered_are_written() {
    let (folder, store) = chain("propagation-files");
    store.set_profile("all", &["titles".into()]).unwrap();
    let audio = [1, 2, 3, 4, 5, 6];
    let [export, delivered, archived] = [EXPORT, OTHER_TAKE, LOST].map(|asset| {
        let path = folder.0.join(format!("{asset}.wav"));
        write_wave(&path, asset, Some("export"), &audio, &[]);
        store.register_file(&path).unwrap();
        store.set_file_profile(path.to_str().unwrap(), Some("all")).unwrap();
        path
    });
    store.archive(LOST).unwrap();
    store.add(OTHER_TAKE, "publication_history", &json!({"event_id": "urn:example:1", "date": "2026-12-31", "channel": {"name": "Two"}}), &privileged("operator")).unwrap();
    while store.run_write_back().unwrap().is_some() {}
    let bytes = [&export, &delivered, &archived].map(|path| std::fs::read(path).unwrap());
    store.add(TAKE, "titles", &main_title("en", "Corrected"), &operator()).unwrap();
    let shown = propagate(&store, TAKE, "titles");
    let item = |uuid: &str| shown["changes"].as_array().unwrap().iter().find(|item| item["uuid"] == uuid).cloned().unwrap_or_default();
    assert_eq!((&item(EXPORT)["files"], &item(LOST)["files"], &shown["files"]), (&json!([{"path": export, "profile": "all"}]), &json!([]), &json!(1)));
    assert_eq!((unchanged(&shown), titles(&store, LOST)), (vec![(OTHER_TAKE, "delivered")], vec!["Corrected".to_string()]));
    let outcome = store.run_write_back().unwrap().unwrap();
    assert_eq!((outcome.path.as_path(), outcome.state), (export.as_path(), "done"));
    assert!(store.run_write_back().unwrap().is_none());
    let has_title = |path: &Path| String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains("Corrected");
    assert!(has_title(&export));
    assert_eq!([std::fs::read(&delivered).unwrap(), std::fs::read(&archived).unwrap()], bytes[1..]);
    // Asked for by name.
    propagate_as(&store, Correction { with_delivered: true, ..correction(TAKE, "titles") }, &operator());
    assert_eq!(store.run_write_back().unwrap().unwrap().path, delivered);
    assert!(has_title(&delivered) && !has_title(&archived));
}

#[test]
fn a_notice_goes_down_only_as_a_privileged_action_and_each_change_is_recorded() {
    let (_folder, store) = chain("propagation-rights");
    let notice = |text: &str| json!({"rights_id": "urn:example:0", "copyright_statement": [{"text": text}], "note": "of the take", "may_leave": true});
    store.add(TAKE, "rights", &notice("(c) 2025"), &privileged("operator")).unwrap();
    store.add(TAKE, "rights", &json!({"rights_id": "urn:example:1", "format_ids": [format!("urn:uuid:{TAKE}#format")]}), &privileged("operator")).unwrap();
    let seen = preview(&store, correction(TAKE, "rights"));
    assert_eq!((&seen["needs"], &seen["not_passed_on"][0]["field"]), (&json!(["rights"]), &json!("format_ids")));
    let plan = seen["plan"].as_str().unwrap();
    assert!(matches!(store.propagate(correction(TAKE, "rights"), plan, &operator()), Err(Error::Refused(reason)) if reason.contains("the rights tier")));
    assert!(store.set_inheritance(EDIT, "rights", None, true, &operator()).is_err());
    propagate_as(&store, correction(TAKE, "rights"), &privileged("operator"));
    let copy = &store.asset(EDIT).unwrap()["entries"]["rights"];
    assert_eq!(copy.as_array().unwrap().len(), 1);
    assert_eq!((&copy[0]["value"]["copyright_statement"][0]["text"], &copy[0]["value"]["note"], &copy[0]["may_leave"]), (&json!("(c) 2025"), &Value::Null, &json!(false)));
    store.change(TAKE, entry_of(&store, TAKE, "rights", 0), &notice("(c) 2026"), &privileged("operator")).unwrap();
    propagate_as(&store, correction(TAKE, "rights"), &privileged("operator"));
    let record = &store.history(Some(EDIT), None, 1).unwrap()[0];
    let text = |side: &str| record[side]["copyright_statement"][0]["text"].clone();
    assert_eq!((text("old"), text("new"), &record["action"], &record["reason"], &record["caller"]), (json!("(c) 2025"), json!("(c) 2026"), &json!("change"), &json!("a test"), &json!("this-computer-with-token")));
    // To make the field local is recorded too: from then on a notice does not come.
    store.set_inheritance(EDIT, "rights", None, true, &privileged("operator")).unwrap();
    assert_eq!(store.history(Some(EDIT), None, 1).unwrap()[0]["new"]["inheritance"], "local");
}

/// A document that a person imports has values of its own.
#[test]
fn an_import_makes_its_fields_local() {
    let (_folder, store) = chain("propagation-import");
    store.add(TAKE, "titles", &main_title("en", "Wintr"), &operator()).unwrap();
    propagate(&store, TAKE, "titles");
    let document = store.ebucore(TAKE).unwrap();
    store.import_ebucore(EDIT, &document, &operator()).unwrap();
    assert_eq!(inheritance(&store, EDIT, "titles")[0]["state"], "inherited", "the same title is no new value");
    store.import_ebucore(EDIT, &document.replace("Wintr", "From the document"), &operator()).unwrap();
    assert_eq!(inheritance(&store, EDIT, "titles")[0]["state"], "local");
}

#[test]
fn a_large_graph_is_corrected_in_one_step_and_a_cut_one_is_not() {
    const ASSETS: u128 = 10_000;
    let folder = Folder::new("propagation-large");
    let store = folder.store();
    let uuid = |number: u128| uuid::Uuid::from_u128(0x019b_7212_0000_7000_9000_0000_0000_0000 + number).to_string();
    store.register_asset(&uuid(0)).unwrap();
    store.add(&uuid(0), "titles", &main_title("en", "Wintr"), &operator()).unwrap();
    // A tree with three branches at each asset, and a second source for each: many ways lead to every asset.
    store
        .write(|transaction| {
            for number in 1..ASSETS {
                transaction.execute("INSERT INTO asset (uuid, role, registered_at, changed_at) VALUES (?1, 'archived', '', '')", [uuid(number)])?;
                for source in [(number - 1) / 3, number / 2] {
                    transaction.execute("INSERT INTO entry (asset_uuid, data_type, position, source_id, changed_at) VALUES (?1, 'relations', 1, 1, '')", [uuid(number)])?;
                    transaction.execute("INSERT INTO relation (entry_id, name, target_uuid) VALUES (last_insert_rowid(), 'isDerivedFrom', ?1)", [uuid(source)])?;
                }
            }
            Ok(())
        })
        .unwrap();
    let (first, own) = (uuid(0), uuid(777));
    store.add(&own, "titles", &main_title("en", "Its own"), &operator()).unwrap();
    let question = correction(&first, "titles");
    let started = Instant::now();
    let seen = store.preview(question, 0, 10).unwrap();
    let preview_time = started.elapsed();
    assert_eq!((&seen["count"], &seen["unchanged_count"], seen["changes"].as_array().unwrap().len()), (&json!(ASSETS - 2), &json!(1), 10));
    assert_eq!(store.preview(question, 9_990, 100).unwrap()["changes"].as_array().unwrap().len(), 8, "the last part");
    let started = Instant::now();
    store.propagate(question, seen["plan"].as_str().unwrap(), &operator()).unwrap();
    println!("{ASSETS} assets: the preview took {preview_time:?}, the correction {:?}", started.elapsed());
    let count = |text: &str| store.connection().query_row("SELECT count(*) FROM entry_text WHERE content = ?1", [text], |row| row.get::<_, i64>(0).map(|count| count as u128)).unwrap();
    assert_eq!((count("Wintr"), count("Its own")), (ASSETS - 1, 1));
    assert_eq!(titles(&store, &uuid(9_999)), ["Wintr"]);
    // More than one walk can reach: it says so, and corrects nothing.
    correct_title(&store, &first, "Winter");
    let cut = store.preview_within(question, 0, 10, 100).unwrap();
    assert_eq!(cut["complete"], false);
    assert!(matches!(store.propagate_within(question, cut["plan"].as_str().unwrap(), &operator(), 100), Err(Error::Refused(reason)) if reason.contains("only some")));
    assert_eq!(count("Winter"), 1);
}

/// A version stack (#158) is no source and no copy, although its members are its versions.
#[test]
fn a_correction_goes_past_a_version_stack() {
    let (_folder, store) = chain("propagation-stack");
    let stack = serde_json::from_value(json!({"title": {"language": "en", "text": "The work"}, "members": [{"uuid": TAKE, "role": "take"}, {"uuid": MIX, "role": "mix"}], "current": MIX, "note": "of the evening"})).unwrap();
    let stack = store.save_stack(&stack, &operator()).unwrap();
    let uuid = stack["uuid"].as_str().unwrap();
    // Somebody also says that the work was made from another take, and the edit says itself whose version it is.
    store.register_asset(OTHER_TAKE).unwrap();
    store.add(uuid, "relations", &json!({"relation": "isDerivedFrom", "target": {"asset": OTHER_TAKE}}), &operator()).unwrap();
    store.add(EDIT, "relations", &json!({"relation": "isVersionOf", "target": {"asset": uuid}}), &operator()).unwrap();
    let before = store.stack(uuid).unwrap();
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    let seen = propagate(&store, TAKE, "titles");
    assert_eq!((changing(&seen), unchanged(&seen)), (vec![EDIT, MIX, SMALL_COPY], vec![]));
    assert_eq!((&seen["changes"][0]["made_from"], &seen["changes"][1]["made_from"]), (&json!([TAKE]), &json!([EDIT])), "not from the stack");
    store.add(OTHER_TAKE, "titles", &main_title("en", "The other"), &operator()).unwrap();
    assert_eq!(propagate(&store, OTHER_TAKE, "titles")["count"], 0);
    let after = store.stack(uuid).unwrap();
    assert_eq!((titles(&store, uuid), &after["revision"], &after["note"], &after["current"]), (vec!["The work".to_string()], &before["revision"], &before["note"], &before["current"]));
    assert!(matches!(store.preview(correction(uuid, "titles"), 0, 10), Err(Error::Refused(reason)) if reason.contains("version stack")));
}

/// A hold on one member closes the stack that it is in, so that nobody takes the member out.
#[test]
fn a_hold_on_a_member_closes_its_stack_and_not_the_other_members() {
    let (_folder, store) = chain("hold-stack");
    store.register_asset(OTHER_TAKE).unwrap();
    let make = |members: Value| serde_json::from_value::<crate::Stack>(members).unwrap();
    let stack = store.save_stack(&make(json!({"members": [{"uuid": TAKE, "role": "take"}, {"uuid": OTHER_TAKE, "role": "take"}]})), &operator()).unwrap();
    let uuid = stack["uuid"].as_str().unwrap();
    let hold = store.place_hold(TAKE, &declared("a claim")).unwrap();
    let results = [
        store.save_stack(&make(json!({"uuid": uuid, "members": [{"uuid": OTHER_TAKE, "role": "take"}]})), &operator()).map(|_| ()),
        store.place_in_stack(uuid, TAKE, Some(5), &operator()).map(|_| ()),
        store.end_stack(uuid, &operator()),
    ];
    assert!(results.iter().all(|result| matches!(result, Err(Error::Refused(reason)) if reason.contains(&hold))), "{results:?}");
    assert!(!store.covering(OTHER_TAKE).unwrap().is_held());
    store.lift_hold(&hold, &declared("settled"), |_| Ok(())).unwrap();
    store.end_stack(uuid, &operator()).unwrap();
}

/// A review note (#157) belongs to one recording. It shows in what was made from it, and no correction copies it or takes it away.
#[test]
fn a_correction_leaves_the_review_notes_alone() {
    let (_folder, store) = chain("propagation-notes");
    let note = |identifier: &str| json!({"identifier": identifier, "text": identifier, "position": {"sample": 0, "sample_rate": 48_000}});
    store.add_note(TAKE, &note("on the take"), &operator()).unwrap();
    store.add_note(EDIT, &note("on the edit"), &operator()).unwrap();
    // The stack of the edit is no source of it, although it has a note of its own.
    let stack = serde_json::from_value(json!({"members": [{"uuid": TAKE, "role": "take"}, {"uuid": EDIT, "role": "mix"}]})).unwrap();
    let stack = store.save_stack(&stack, &operator()).unwrap();
    store.add_note(stack["uuid"].as_str().unwrap(), &note("on the stack"), &operator()).unwrap();
    let own = |asset: &str| -> Vec<Value> { store.asset(asset).unwrap()["entries"]["text_lines"].as_array().cloned().unwrap_or_default() };
    let before = [TAKE, EDIT, MIX].map(own);
    assert_eq!(before.each_ref().map(Vec::len), [1, 1, 0]);
    store.add(TAKE, "titles", &main_title("en", "Winter"), &operator()).unwrap();
    propagate(&store, TAKE, "titles");
    assert_eq!([TAKE, EDIT, MIX].map(own), before);
    assert!(store.preview(correction(TAKE, "text_lines"), 0, 10).is_err());
    let shown = store.notes(EDIT).unwrap();
    let assets: Vec<&Value> = shown["notes"].as_array().unwrap().iter().map(|note| &note["asset"]).collect();
    assert!(assets.contains(&&json!(TAKE)) && assets.contains(&&json!(EDIT)) && assets.len() == 2, "{shown}");
}

/// Thousands of values that all differ are paired soon: the catalogue waits meanwhile.
#[test]
fn thousands_of_values_are_corrected_soon() {
    const COUNT: usize = 2000;
    let (_folder, store) = chain("propagation-many");
    for (asset, name) in [(TAKE, "New"), (EDIT, "Old")] {
        let titles: String = (0..COUNT).map(|number| format!("<ebucore:title><dc:title>{name} {number}</dc:title></ebucore:title>")).collect();
        let document = store.ebucore(asset).unwrap().replace("</ebucore:coreMetadata>", &format!("{titles}</ebucore:coreMetadata>"));
        store.import_ebucore(asset, &document, &operator()).unwrap();
        assert_eq!(titles_count(&store, asset), COUNT);
    }
    store.set_inheritance(EDIT, "titles", Some("main"), false, &operator()).unwrap();
    let start = Instant::now();
    propagate(&store, TAKE, "titles");
    assert_eq!(titles(&store, EDIT), titles(&store, TAKE));
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

fn titles_count(store: &Store, uuid: &str) -> usize {
    titles(store, uuid).len()
}
