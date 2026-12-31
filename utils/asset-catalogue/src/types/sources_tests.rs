// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the sources (WardBeckSystems/WBSps.ca-Site-building-tools#181).

use super::*;
use crate::tests::{check_schema, found, operator, write_wave, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// The flow, the microphone and the take, as a person writes them.
fn three() -> [Value; 3] {
    [json!({"language": "en", "text": "Flow STUDIO 1 <left & right>"}), json!({"language": "fr-CA", "text": "Micro de l’alto, sur pied"}), json!({"text": "Take 7"})]
}

fn sources(asset: &Value) -> Vec<Value> {
    asset["entries"]["sources"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue.
#[test]
fn a_derived_file_names_its_source() {
    let folder = Folder::new("sources");
    let store = folder.store();
    let (take, export) = (folder.0.join("take.wav"), folder.0.join("export.wav"));
    write_wave(&take, TAKE, None, &[1; 6], &[]);
    write_wave(&export, EXPORT, Some("export"), &[2; 6], &[]);
    assert!(sources(&store.register_file(&take).unwrap()).is_empty(), "nobody declared what the take was made from");
    let asset = store.register_file(&export).unwrap();
    let named = json!({"text": format!("urn:uuid:{TAKE}")});
    assert_eq!((sources(&asset), &asset["entries"]["sources"][0]["source"]["kind"]), (vec![named.clone()], &json!("file")));
    let document = store.ebucore(EXPORT).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains(&format!("<dc:source>urn:uuid:{TAKE}</dc:source>")), "{document}");
    // The same file again adds nothing, and what a person removed stays away.
    let again = store.register_file(&export).unwrap();
    assert_eq!((&again["entries"], &again["revision"]), (&asset["entries"], &asset["revision"]));
    store.remove(EXPORT, asset["entries"]["sources"][0]["entry_id"].as_i64().unwrap(), &operator()).unwrap();
    assert!(sources(&store.register_file(&export).unwrap()).is_empty());
}

#[test]
fn the_flow_the_microphone_and_the_take_go_through_a_document() {
    let folder = Folder::new("sources-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for source in three() {
        store.add(TAKE, "sources", &source, &operator()).unwrap();
    }
    assert_eq!(found(&store, "micro alto"), ["Micro de l’alto, sur pied"]);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (_, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(sources(&asset), three());
    assert_eq!(store.import_ebucore(TAKE, &document, &operator()).unwrap().0.added, 0);
}

#[test]
fn a_wrong_source_is_refused_with_its_reason() {
    for (source, reason) in [(json!({"text": " "}), "is empty"), (json!({"text": "Take", "language": "in English"}), "not a language tag"), (json!({"text": "Take", "kind": "take"}), "unknown field")] {
        let result = (crate::DataType::of::<SourceStatement>().check)(&source);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{source}: {result:?}");
    }
}
