// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the descriptions (WardBeckSystems/WBSps.ca-Site-building-tools#175). Every name is invented.

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A synopsis in two languages, a take note and a room note, and between them every field that a description can have.
fn all() -> Vec<Value> {
    vec![
        json!({
            "texts": [{"language": "en", "text": "A concert in the snow.\nIn two parts."}, {"language": "fr-CA", "text": "Un concert <dans> la neige."}],
            "type": {"label": "Synopsis", "link": "https://www.ebu.ch/metadata/cs/ebu_DescriptionTypeCodeCS.xml#2"},
            "dates": {"start_date": "2026-12-01", "end_date": "2026-12-30"}, "length": 150, "geographical_scope": "CA", "geographical_exclusion_scope": "US", "note": "for the guide",
        }),
        json!({"texts": [{"language": "en", "text": "Take 3: a chair creaks at bar 12"}], "type": {"label": "take note"}, "attributor": {"who": "organisation", "names": [{"text": "Test Radio"}]}}),
        json!({"texts": [{"language": "en", "text": "Curtains closed, piano lid half open"}], "type": {"label": "room note"}}),
    ]
}

/// The "done when" of the issue.
#[test]
fn several_typed_descriptions_come_back_from_a_document() {
    let folder = Folder::new("descriptions");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for description in all() {
        store.add(TAKE, "descriptions", &description, &operator()).unwrap();
    }
    assert_eq!(values_of(&store.asset(TAKE).unwrap(), "descriptions"), all());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in ["<ebucore:description typeLabel=\"Synopsis\"", "<dc:description xml:lang=\"fr-CA\">Un concert &lt;dans&gt; la neige.</dc:description>", "<ebucore:description typeLabel=\"room note\">"] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "descriptions"), all());
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &operator()).unwrap().0.added, 0);
}

#[test]
fn the_author_of_a_note_is_named_only_when_that_is_declared() {
    let folder = Folder::new("descriptions-author");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let mut note = json!({"texts": [{"text": "Take 4 is good"}], "attributor": {"who": "person", "names": [{"text": "Testa Listener"}]}});
    let asset = store.add(TAKE, "descriptions", &note, &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    assert!(document.contains("Take 4 is good") && !document.contains("Testa"), "{document}");
    note["attributor"]["agreed"] = json!(true);
    store.change(TAKE, asset["entries"]["descriptions"][0]["entry_id"].as_i64().unwrap(), &note, &operator()).unwrap();
    assert!(store.ebucore(TAKE).unwrap().contains("Testa Listener"));
}

#[test]
fn a_description_is_found_by_its_words_its_type_and_its_language() {
    let folder = Folder::new("descriptions-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for description in all() {
        store.add(TAKE, "descriptions", &description, &operator()).unwrap();
    }
    for (words, text) in [("chair bar", "Take 3: a chair creaks at bar 12"), ("neige", "Un concert <dans> la neige."), ("room", "room note"), ("guide", "for the guide")] {
        assert_eq!(found(&store, words), [text]);
    }
}

#[test]
fn a_wrong_description_is_refused_with_its_reason() {
    let texts = json!([{"text": "One"}]);
    for (description, reason) in [
        (json!({"texts": []}), "needs a text"),
        (json!({"texts": [{"language": "en", "text": "One"}, {"language": "en", "text": "Two"}]}), "two texts in the language en"),
        (json!({"texts": texts, "type": {}}), "needs a label or a link"),
        (json!({"texts": texts, "dates": {"date": "yesterday"}}), "not in the form"),
        (json!({"texts": texts, "attributor": {"who": "person", "names": []}}), "needs a name"),
        (json!({"texts": texts, "length": 0}), "1 or more"),
        (json!({"texts": texts, "geographical_scope": ""}), "is empty"),
        (json!({"texts": texts, "kind": "main"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Description>().check)(&description);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{description}: {result:?}");
    }
}

#[test]
fn what_a_description_loses_is_told() {
    let folder = Folder::new("descriptions-lost");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:description castFlag="true"><dc:description>One</dc:description><e:attributor/></e:description><e:description length="long"><dc:description>Two</dc:description></e:description></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "descriptions"), [json!({"texts": [{"text": "One"}]})]);
    let told = imported.not_read.join("\n");
    assert!(["castFlag", "attributor: it has no person", "is not a number"].iter().all(|part| told.contains(part)), "{told}");
}
