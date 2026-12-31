// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the versions (WardBeckSystems/WBSps.ca-Site-building-tools#186).

use super::*;
use crate::tests::{check_schema, found, operator, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// Three revisions of a mix, the first one first.
const REVISIONS: [&str; 3] = ["019b7212-0000-7000-8000-000000000021", "019b7212-0000-7000-8000-000000000022", "019b7212-0000-7000-8000-000000000023"];

fn versions(asset: &Value) -> Vec<Value> {
    asset["entries"]["versions"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue: both are read from the exported document alone.
#[test]
fn each_mix_revision_exports_its_label_and_its_parent() {
    let folder = Folder::new("versions");
    let store = folder.store();
    let labels = ["Mix 1", "Mix 2 <louder>", "Mix 3"];
    for (position, uuid) in REVISIONS.iter().enumerate() {
        store.register_asset(uuid).unwrap();
        store.add(uuid, "versions", &json!({"label": labels[position], "language": "en", "type": {"label": "mix revision"}}), &operator()).unwrap();
        if let Some(parent) = position.checked_sub(1) {
            store.add(uuid, "relations", &json!({"relation": "isVersionOf", "target": {"asset": REVISIONS[parent]}}), &operator()).unwrap();
        }
    }
    for (position, uuid) in REVISIONS.iter().enumerate() {
        let text = store.ebucore(uuid).unwrap();
        check_schema(&folder, &text);
        let document = roxmltree::Document::parse(&text).unwrap();
        let of = |name: &'static str| document.descendants().filter(move |node| node.tag_name().name() == name).filter_map(crate::xml::text_of).collect::<Vec<_>>();
        assert_eq!(of("version"), [labels[position]]);
        let parent: Vec<String> = position.checked_sub(1).map(|parent| format!("urn:uuid:{}", REVISIONS[parent])).into_iter().collect();
        assert_eq!(of("isVersionOf"), parent, "{text}");
    }
    let stack = store.lineage(REVISIONS[0]).unwrap();
    assert_eq!(stack["descendants"].as_array().unwrap().iter().map(|step| &step["uuid"]).collect::<Vec<_>>(), REVISIONS[1..].iter().collect::<Vec<_>>());
}

#[test]
fn a_version_goes_through_a_document_and_is_found() {
    let folder = Folder::new("versions-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    let all = [
        json!({"label": "sans voix", "language": "fr-CA", "type": {"label": "music and effects", "link": "https://ward-beck.ca/music-and-effects"}}),
        json!({"label": "v3"}),
    ];
    for version in &all {
        store.add(TAKE, "versions", version, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (_, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(versions(&asset), all);
    assert_eq!(store.import_ebucore(TAKE, &document, &operator()).unwrap().0.added, 0);
    assert_eq!((found(&store, "sans voix").len(), found(&store, "effects").len()), (2, 2));
}

#[test]
fn a_wrong_version_is_refused_with_its_reason() {
    for (version, reason) in [
        (json!({"label": ""}), "is empty"),
        (json!({"label": "v3", "language": "in French"}), "not a language tag"),
        (json!({"label": "v3", "type": {}}), "needs a label or a link"),
        (json!({"label": "v3", "version_of": TAKE}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Version>().check)(&version);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{version}: {result:?}");
    }
}
