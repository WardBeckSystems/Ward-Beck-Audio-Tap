// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the controlled vocabularies in the catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#194 and #177), on
//! the made-up scheme files of `utils/controlled-vocabularies/tests/schemes`. The lists of the EBU (European Broadcasting
//! Union) are not in this repository.

use super::*;
use crate::tests::{operator, values_of, Folder, EXPORT, TAKE};
use std::path::Path;

const GENRES: &str = "https://www.ebu.ch/metadata/cs/ebu_TestGenreCS.xml";

fn genre(label: &str, identifier: &str) -> Value {
    json!({"kind": "genre", "term": {"label": label, "link": format!("{GENRES}#{identifier}")}})
}

/// One test: the lists are one value for the whole program, and no other test of this crate has a term of these schemes.
#[test]
fn a_genre_is_checked_against_its_list_when_the_folder_is_there() {
    let folder = Folder::new("vocabularies");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    // No folder is named: a term is a link and a label, and nobody compared it with a list.
    assert!(lists().is_none());
    let asset = store.add(TAKE, "types", &genre("No such genre", "99"), &operator()).unwrap();
    let entry = asset["entries"]["types"][0]["entry_id"].as_i64().unwrap();
    // A term that the catalogue made itself (the scheme of the UUID (Universally Unique Identifier) of the asset) is in the answer too, with no entry.
    let own = json!({"data_type": "identifiers", "entry_id": null, "field": "scheme", "label": "UUID", "link": "https://www.ebu.ch/metadata/cs/ebu_IdentifierTypeCodeCS.xml#5.1", "checked": "not checked against a list"});
    assert_eq!(store.terms_checked(TAKE).unwrap(), json!({"lists": false, "terms": [
        own,
        {"data_type": "types", "entry_id": entry, "field": "term", "label": "No such genre", "link": format!("{GENRES}#99"), "checked": "not checked against a list"},
    ]}));
    let document_of_before = store.ebucore(TAKE).unwrap();
    store.remove(TAKE, entry, &operator()).unwrap();

    let schemes = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../controlled-vocabularies/tests/schemes"));
    set(Some(Vocabularies::from_folder(schemes).unwrap()));
    // The done-when of #177: a genre is picked from the scheme, not typed.
    for (value, reason) in [
        (genre("No such genre", "99"), "#99 is not in its list"),
        (genre("Noise", "2"), "has the label \"Music\" in its list"),
        (json!({"kind": "objectType", "term": {"label": "Tape", "link": format!("{GENRES}#7")}}), "the objectType"),
    ] {
        let told = store.add(TAKE, "types", &value, &operator()).unwrap_err().to_string();
        assert!(told.contains(reason), "{told}");
    }
    store.add(TAKE, "types", &genre("Music", "2"), &operator()).unwrap();
    store.add(TAKE, "types", &genre("musique", "2"), &operator()).unwrap();
    // A retired term stays possible: an old record has it. A scheme that is not in the folder is not checked.
    store.add(TAKE, "types", &genre("Reading of the meter", "1.2"), &operator()).unwrap();
    store.add(TAKE, "types", &json!({"kind": "genre", "term": {"label": "Other", "link": "https://www.ebu.ch/metadata/cs/ebu_AbsentCS.xml#1"}}), &operator()).unwrap();
    // Every term of the asset, also that of another data type.
    store.add(TAKE, "versions", &json!({"label": "Mix 2", "type": {"label": "Line-up music", "link": format!("{GENRES}#2.1")}}), &operator()).unwrap();
    let report = store.terms_checked(TAKE).unwrap();
    let verdicts: Vec<(&str, &str)> = report["terms"].as_array().unwrap().iter().map(|term| (term["label"].as_str().unwrap(), term["checked"].as_str().unwrap())).collect();
    assert_eq!((report["lists"].as_bool(), verdicts), (Some(true), vec![
        ("UUID", "not checked against a list"), ("Music", "in its list"), ("musique", "in its list"), ("Reading of the meter", "in its list, and retired there"), ("Other", "not checked against a list"),
        ("Line-up music", "in its list"),
    ]));
    // A document with a genre that its list does not have: that value is told and not kept, the others are.
    let (imported, asset) = store.import_ebucore(EXPORT, &document_of_before, &operator()).unwrap();
    assert!(imported.not_read.iter().any(|told| told.contains("types: the genre") && told.contains("is not in its list")), "{:?}", imported.not_read);
    assert_eq!(values_of(&asset, "types"), Vec::<Value>::new());
    let (imported, asset) = store.import_ebucore(EXPORT, &store.ebucore(TAKE).unwrap(), &operator()).unwrap();
    assert_eq!((imported.not_read, values_of(&asset, "types").len()), (vec![], 4));
    set(None);
    assert_eq!(store.terms_checked(TAKE).unwrap()["lists"], false);
}

/// The done-when of #194: each field that is not EBUCore is documented with its namespace. README.md has the table.
#[test]
fn each_data_type_that_is_not_ebucore_is_documented_with_its_namespace() {
    let readme = include_str!("../README.md");
    let section = readme.split("## Vocabularies and extensions").nth(1).and_then(|rest| rest.split("\n## ").next()).expect("the section");
    for data_type in crate::types::DATA_TYPES.iter().filter(|data_type| data_type.elements.is_empty()) {
        let row = section.lines().find(|line| line.starts_with('|') && line.contains(&format!("`{}`", data_type.name)));
        assert!(row.is_some_and(|row| row.contains("| none | no |")), "{} is not EBUCore: name it in the table of README.md", data_type.name);
    }
    // And a document has no namespace but those of EBUCore and Dublin Core.
    let folder = Folder::new("vocabularies-namespaces");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    let namespaces: Vec<&str> = document.match_indices("xmlns:").map(|(place, _)| document[place..].split('"').nth(1).unwrap()).collect();
    assert_eq!(namespaces, ["urn:ebu:metadata-schema:ebucore", "http://purl.org/dc/elements/1.1/"]);
}
