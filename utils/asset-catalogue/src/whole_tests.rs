// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the catalogue as one document: out of one catalogue and into an empty one, the records are the same.

use super::*;
use crate::holds::HISTORIES;
use crate::tests::every_type::values;
use crate::tests::files::every_type_for_a_file;
use crate::tests::{found, main_title, operator, privileged, write_wave, Folder, EXPORT, TAKE};
use crate::types::people::Party;
use crate::types::DATA_TYPES;
use crate::{Edit, Source};

const ALONE: &str = "019b7212-0000-7000-8000-000000000051";

/// Makes a catalogue with a take that has a value of every data type, an export of it with a profile, an asset with no file, a
/// provider, and a field that is inherited.
fn filled(folder: &Folder) -> Store {
    let (take, export) = (folder.0.join("take.wav"), folder.0.join("take export.wav"));
    write_wave(&take, TAKE, None, &[1, 2, 3, 4, 5, 6], &[]);
    write_wave(&export, EXPORT, Some("export"), &[4, 5, 6], &[]);
    let store = folder.store();
    store.register_file(&take).unwrap();
    store.register_file(&export).unwrap();
    store.register_asset(ALONE).unwrap();
    store.set_profile("interchange", &every_type_for_a_file()).unwrap();
    store.set_file_profile(export.to_str().unwrap(), Some("interchange")).unwrap();
    let provider: Party = serde_json::from_value(json!({"who": "organisation", "names": [{"text": "Example Archive"}]})).unwrap();
    store.set_provider(Some(&provider)).unwrap();
    store.set_inheritance(EXPORT, "titles", Some("main"), true, &operator()).unwrap();
    // The hold comes last: it closes everything else.
    let (holds, others): (Vec<_>, Vec<_>) = values().into_iter().partition(|(name, _)| *name == "holds");
    for (data_type, value) in others.into_iter().chain(holds) {
        let edit = if HISTORIES.contains(&data_type) { Edit::by_system(Source::of("operator")) } else { privileged("operator") };
        store.add(TAKE, data_type, &value, &edit).unwrap();
    }
    store.add(ALONE, "titles", &main_title("fr-CA", "Seule"), &Edit { source: Source { kind: "operator".into(), name: Some("A. Person".into()), reference: None }, ..operator() }).unwrap();
    store
}

/// Gives the document without the time at which it was made.
fn records(mut document: Value) -> Value {
    document.as_object_mut().unwrap().remove("exported_at");
    document
}

#[test]
fn an_export_into_an_empty_catalogue_gives_the_same_records() {
    let (first, second) = (Folder::new("whole-first"), Folder::new("whole-second"));
    let store = filled(&first);
    let document = store.export_whole(0, 0).unwrap();
    assert_eq!((&document["schema"], &document["count"], &document["next"], document["assets"].as_array().unwrap().len()), (&json!(SCHEMA), &json!(3), &Value::Null, 3));
    for data_type in DATA_TYPES {
        let take = document["assets"].as_array().unwrap().iter().find(|asset| asset["uuid"] == TAKE).unwrap();
        assert!(!take["entries"][data_type.name].as_array().unwrap().is_empty(), "the take has no {} in the document", data_type.name);
    }
    // Any program reads it: it is text, and it says what it leaves out.
    let text = serde_json::to_string(&document).unwrap();
    assert!(text.contains("Hidden") && text.contains("A. Person") && text.contains("urn:example:rights:1"), "it has everything, so the route asks who may read it");
    assert_eq!(document["left_out"].as_array().unwrap().len(), LEFT_OUT.len());
    let other = second.store();
    let done = other.import_whole(&serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!((&done["assets"], &done["already_there"], &done["not_kept"]), (&json!(3), &json!([]), &json!([])), "{done}");
    let entries: usize = document["assets"].as_array().unwrap().iter().flat_map(|asset| asset["entries"].as_object().unwrap().values()).map(|list| list.as_array().unwrap().len()).sum();
    assert_eq!(done["entries"], json!(entries));
    assert_eq!(records(other.export_whole(0, 0).unwrap()), records(document.clone()));
    // The values are found, the hold holds, and the page gets the asset as from the first catalogue.
    assert_eq!((found(&other, "seule"), found(&other, "winter")), (vec!["Seule".to_string()], vec!["Winter".to_string()]));
    assert_eq!(other.life(TAKE).unwrap()["held"], json!(true));
    let shown = |store: &Store, uuid: &str| {
        let mut asset = store.asset(uuid).unwrap();
        for entry in asset["entries"].as_object_mut().unwrap().values_mut().flat_map(|list| list.as_array_mut().unwrap()) {
            entry.as_object_mut().unwrap().remove("entry_id");
        }
        for file in asset["files"].as_array_mut().unwrap() {
            file.as_object_mut().unwrap().remove("write_back");
        }
        asset
    };
    for uuid in [TAKE, EXPORT, ALONE] {
        assert_eq!(shown(&other, uuid), shown(&store, uuid), "{uuid}");
    }
    // The same document again adds nothing and changes nothing.
    let again = other.import_whole(&document).unwrap();
    assert_eq!((&again["assets"], &again["entries"], again["already_there"].as_array().unwrap().len()), (&json!(0), &json!(0), 3));
    assert_eq!(records(other.export_whole(0, 0).unwrap()), records(document));
}

#[test]
fn a_large_catalogue_is_read_in_parts_and_a_wrong_document_changes_nothing() {
    let (first, second) = (Folder::new("whole-parts"), Folder::new("whole-wrong"));
    let store = filled(&first);
    let mut uuids = Vec::new();
    let mut offset = Some(0);
    while let Some(start) = offset {
        let part = store.export_whole(start, 1).unwrap();
        uuids.extend(part["assets"].as_array().unwrap().iter().map(|asset| asset["uuid"].as_str().unwrap().to_string()));
        offset = part["next"].as_u64().map(|next| next as u32);
    }
    assert_eq!(uuids, [TAKE, EXPORT, ALONE]);
    assert_eq!(store.export_whole(9, 0).unwrap()["assets"], json!([]));
    let other = second.store();
    for (wrong, reason) in [(json!({"schema": "other/1", "assets": []}), "not an export"), (json!({"schema": SCHEMA}), "no list of assets"), (json!({"schema": SCHEMA, "assets": [{"uuid": "take"}]}), "an asset of the document")] {
        let refused = other.import_whole(&wrong).unwrap_err().to_string();
        assert!(refused.contains(reason), "{refused}");
    }
    // A value that the data type of today refuses is told, and the rest of the asset is kept. So is a place that another asset has.
    let mut document = store.export_whole(0, 0).unwrap();
    let alone = document["assets"].as_array_mut().unwrap().iter_mut().find(|asset| asset["uuid"] == ALONE).unwrap();
    alone["entries"]["titles"].as_array_mut().unwrap().push(json!({"value": {"kind": "main", "texts": []}, "source": {"kind": "operator"}}));
    alone["entries"]["tittles"] = json!([{"value": {}, "source": {"kind": "operator"}}]);
    alone["files"] = json!([{"path": first.0.join("take.wav"), "profile": "no such profile"}]);
    let done = other.import_whole(&document).unwrap();
    let told: Vec<&str> = done["not_kept"].as_array().unwrap().iter().map(|refused| refused["what"].as_str().unwrap()).collect();
    assert_eq!((&done["assets"], told), (&json!(3), vec!["titles", "tittles", "files"]), "{done}");
    assert_eq!(found(&other, "seule"), ["Seule"]);
    assert_eq!(other.asset(ALONE).unwrap()["files"], json!([]));
    assert!(matches!(other.import_whole(&json!({"schema": SCHEMA, "assets": [{"uuid": TAKE, "role": "master", "registered_at": "x", "changed_at": "x"}]})), Ok(done) if done["already_there"] == json!([TAKE])));
    let empty = Folder::new("whole-role");
    let two = json!({"schema": SCHEMA, "assets": [{"uuid": ALONE, "role": "archived", "registered_at": "x", "changed_at": "x"}, {"uuid": TAKE, "role": "master", "registered_at": "x", "changed_at": "x"}]});
    assert!(empty.store().import_whole(&two).unwrap_err().to_string().contains("role is archived or export"));
    assert_eq!(empty.store().export_whole(0, 0).unwrap()["count"], 0, "and nothing of that document is kept");
}
