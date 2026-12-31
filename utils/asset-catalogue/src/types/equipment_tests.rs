// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the microphones and the equipment (WardBeckSystems/WBSps.ca-Site-building-tools#193).

use super::*;
use crate::tests::{check_schema, found, operator, privileged, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A microphone with every field, and a device with one.
fn both() -> [Value; 2] {
    [
        json!({
            "kind": "microphone", "type": {"label": "ribbon microphone", "link": "https://ward-beck.ca/ribbon"}, "names": [{"language": "en", "text": "Alto microphone"}, {"language": "fr-CA", "text": "Micro de l’alto"}],
            "brand": "Brand & Sons", "model": "R 1", "reference": "0042", "descriptions": [{"text": "on a stand"}],
            "position": {"sample": 48_000, "sample_rate": 48_000, "duration_samples": 96_000, "timecode": {"value": "10:00:01:00"}},
            "agent": {"who": "person", "names": [{"text": "A. Person"}], "agreed": true},
        }),
        json!({"kind": "equipment", "model": "M460"}),
    ]
}

fn equipment(asset: &Value) -> Vec<Value> {
    asset["entries"]["equipment"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue is a written decision (equipment.rs and README.md). This is the subset of it.
#[test]
fn the_microphones_and_the_equipment_go_through_a_document() {
    let folder = Folder::new("equipment");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for value in both() {
        store.add(TAKE, "equipment", &value, &privileged("operator")).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains("<ebucore:artefact typeLabel=\"audio equipment\"><ebucore:artefactModel>M460</ebucore:artefactModel></ebucore:artefact>"), "{document}");
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &privileged("import")).unwrap();
    let mut expected = both();
    expected[0]["agent"].as_object_mut().unwrap().remove("agreed");
    assert_eq!((equipment(&asset), imported.not_read), (expected.to_vec(), vec![]));
    assert_eq!(store.import_ebucore(TAKE, &document, &privileged("import")).unwrap().0.added, 0);
    assert_eq!((found(&store, "ribbon").len(), found(&store, "m460").len(), found(&store, "0042").len()), (2, 2, 2));
}

#[test]
fn what_is_out_of_scope_is_told_and_not_kept() {
    let folder = Folder::new("equipment-scope");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata>
        <artefact typeLabel="Microphone"><artefacttype>lavalier</artefacttype><artefactPrice><value>7</value></artefactPrice></artefact>
        <artefact typeLabel="vase"><artefactName>Vase</artefactName></artefact>
        <props/><costume/><food/><animal/></coreMetadata></ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(equipment(&asset), [json!({"kind": "microphone", "type": {"label": "lavalier"}})]);
    for reason in ["artefact: not kept: artefactPrice", "\"vase\" is out of scope", "props:", "costume:", "food:", "animal:"] {
        assert_eq!(imported.not_read.iter().filter(|told| told.contains(reason)).count(), 1, "{reason}: {imported:?}");
    }
}

#[test]
fn a_wrong_device_is_refused_with_its_reason() {
    for (value, reason) in [
        (json!({"kind": "costume", "model": "7"}), "unknown variant"),
        (json!({"kind": "microphone"}), "needs a name"),
        (json!({"kind": "microphone", "brand": ""}), "is empty"),
        (json!({"kind": "microphone", "brand": "B", "price": 7}), "unknown field"),
        (json!({"kind": "microphone", "brand": "B", "position": {"sample": 0, "sample_rate": 1}}), "is not from 8000"),
    ] {
        let result = (crate::DataType::of::<Equipment>().check)(&value);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{value}: {result:?}");
    }
}
