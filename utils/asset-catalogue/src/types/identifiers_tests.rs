// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the identifiers (WardBeckSystems/WBSps.ca-Site-building-tools#172).

use super::*;
use crate::tests::{check_schema, found, operator, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A recording code with its term, and a house number with every field that an identifier can have.
fn both() -> [Value; 2] {
    [
        json!({"value": "CA-ABC-26-00001", "scheme": {"label": "ISRC", "link": "https://www.ebu.ch/metadata/cs/ebu_IdentifierTypeCodeCS.xml#3.7"}}),
        json!({
            "value": "WBS/2026/17", "scheme": {"label": "house number", "namespace": "ward-beck"}, "format": {"label": "place/year/number"},
            "attributor": {"organisation": "Ward & Beck", "link": "https://ward-beck.ca"}, "note": "on the box",
        }),
    ]
}

/// The "done when" of the issue.
#[test]
fn every_asset_exports_its_uuid_and_each_external_identifier_with_its_scheme() {
    let folder = Folder::new("identifiers");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let primary = format!("<ebucore:identifier typeLabel=\"UUID\" typeLink=\"{UUID_TERM}\"><dc:identifier>urn:uuid:{TAKE}</dc:identifier></ebucore:identifier>");
    let document = store.ebucore(TAKE).unwrap();
    assert!(document.contains(&primary), "an asset with nothing entered: {document}");
    check_schema(&folder, &document);
    for identifier in both() {
        store.add(TAKE, "identifiers", &identifier, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains(&primary));
    assert!(document.contains("typeLabel=\"ISRC\" typeLink=\"https://www.ebu.ch/metadata/cs/ebu_IdentifierTypeCodeCS.xml#3.7\"><dc:identifier>CA-ABC-26-00001<"), "{document}");
    // The other way. The UUID (Universally Unique Identifier) of the first asset is an external identifier for the second one, and its own is known.
    store.register_asset(EXPORT).unwrap();
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert!(!imported.not_read.iter().any(|reason| reason.contains("identifier")), "{imported:?}");
    let values: Vec<&Value> = asset["entries"]["identifiers"].as_array().unwrap().iter().map(|entry| &entry["value"]).collect();
    assert_eq!(values[0]["value"], format!("urn:uuid:{EXPORT}"));
    assert_eq!(values[2..], both().iter().collect::<Vec<_>>());
    let (own, _) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!(own.added, 0);
}

#[test]
fn the_uuid_is_first_and_cannot_be_edited_or_entered_again() {
    let folder = Folder::new("identifiers-uuid");
    let store = folder.store();
    let asset = store.register_asset(TAKE).unwrap();
    let primary = &asset["entries"]["identifiers"][0];
    assert_eq!((&primary["entry_id"], &primary["value"]["value"]), (&Value::Null, &json!(format!("urn:uuid:{TAKE}"))));
    assert!(matches!(store.add(TAKE, "identifiers", &primary["value"], &operator()), Err(crate::Error::Refused(reason)) if reason.contains("already")));
}

#[test]
fn an_identifier_is_found_by_its_whole_or_its_start_and_by_its_scheme() {
    let folder = Folder::new("identifiers-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for identifier in both() {
        store.add(TAKE, "identifiers", &identifier, &operator()).unwrap();
    }
    for words in ["CA-ABC-26-00001", "ca-abc", "WBS/2026/17", "isrc", "beck"] {
        assert_eq!(found(&store, words).len(), 1, "{words}");
    }
    assert!(found(&store, "CA-ABD").is_empty());
}

#[test]
fn a_wrong_identifier_is_refused_with_its_reason() {
    let scheme = json!({"label": "ISRC"});
    for (identifier, reason) in [
        (json!({"value": "CA-ABC-26-00001"}), "needs its scheme"),
        (json!({"value": "", "scheme": scheme}), "is empty"),
        (json!({"value": " A", "scheme": scheme}), "spaces around it"),
        (json!({"value": "A", "scheme": {}}), "needs a label or a link"),
        (json!({"value": "A", "scheme": scheme, "attributor": {"organisation": ""}}), "is empty"),
        (json!({"value": "A", "scheme": scheme, "attributor": {"organisation": "B", "link": "B"}}), "is not a link"),
        (json!({"scheme": scheme}), "missing field"),
    ] {
        let result = (crate::DataType::of::<Identifier>().check)(&identifier);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{identifier}: {result:?}");
    }
}

#[test]
fn a_person_as_attributor_is_told_and_not_kept() {
    let folder = Folder::new("identifiers-person");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:identifier typeLabel="house"><dc:identifier>7</dc:identifier><e:attributor><e:contactDetails><e:name>A. Person</e:name></e:contactDetails></e:attributor></e:identifier>
        <e:identifier><dc:identifier>8</dc:identifier></e:identifier></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(asset["entries"]["identifiers"][1]["value"], json!({"value": "7", "scheme": {"label": "house"}}));
    assert_eq!(imported.not_read.len(), 2, "{imported:?}");
    assert!(imported.not_read[0].contains("attributor") && imported.not_read[1].contains("needs its scheme"));
}

/// A house number finds its assets only when all of it is the same (WardBeckSystems/WBSps.ca-Site-building-tools#166).
#[test]
fn an_identifier_finds_its_assets_only_when_all_of_it_is_the_same() {
    let folder = Folder::new("identifiers-exact");
    let store = folder.store();
    let house = |value: &str| json!({"value": value, "scheme": {"label": "House number"}});
    for (asset, values) in [(TAKE, vec![house("001234"), json!({"value": "77", "scheme": {"label": "ISRC"}})]), (EXPORT, vec![house("1234"), house("0012345"), house("77")])] {
        store.register_asset(asset).unwrap();
        for value in values {
            store.add(asset, "identifiers", &value, &operator()).unwrap();
        }
    }
    let assets = |value: &str, scheme: Option<&str>| store.assets_with_identifier(value, scheme).unwrap();
    assert_eq!(assets("001234", None), [TAKE], "not the number without its zeros, and not a longer one");
    assert_eq!(assets("1234", Some("house NUMBER")), [EXPORT]);
    assert_eq!(assets("00123", None), Vec::<String>::new(), "the start of a number is not the number");
    let mut both = vec![TAKE.to_string(), EXPORT.to_string()];
    both.sort();
    assert_eq!(assets("77", None), both, "two assets have it: the caller sees both");
    assert_eq!(assets("77", Some("house number")), [EXPORT]);
    assert!(store.assets_with_identifier("", None).is_err());
}
