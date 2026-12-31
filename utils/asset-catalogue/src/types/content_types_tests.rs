// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the type, genre and audience (WardBeckSystems/WBSps.ca-Site-building-tools#177).

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

const GENRE: &str = "https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#3.1.1.10.4";

/// One value of each kind, with every field that a value can have.
fn all() -> Vec<Value> {
    vec![
        json!({"kind": "genre", "term": {"label": "Music", "link": GENRE}, "level": "1", "note": "the main one"}),
        json!({"kind": "objectType", "term": {"label": "Programme", "link": "https://terms.example/object#1"}}),
        json!({"kind": "targetAudience", "term": {"label": "Children", "link": "https://terms.example/audience#4"}, "system": {"label": "Example system"}, "reason": "no strong language"}),
        json!({"kind": "audienceLevel", "term": {"label": "Primary school", "link": "https://terms.example/level#2"}}),
        json!({"kind": "contentFormat", "term": {"label": "Concert", "link": "https://terms.example/format#9", "language": "en"}, "level": "2"}),
    ]
}

/// The "done when" of the issue, as far as it goes without the vocabularies (#194): text with no term is refused.
#[test]
fn a_genre_is_picked_from_a_scheme_and_not_typed() {
    let folder = Folder::new("types");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for typed in [json!({"label": "Music"}), json!({"link": GENRE}), json!({"label": "Music", "link": "music"}), json!({})] {
        let result = store.add(TAKE, "types", &json!({"kind": "genre", "term": typed}), &operator());
        assert!(matches!(&result, Err(crate::Error::Refused(_))), "{typed}: {result:?}");
    }
    let asset = store.add(TAKE, "types", &all()[0], &operator()).unwrap();
    assert_eq!(values_of(&asset, "types"), all()[..1]);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains(&format!("<ebucore:type note=\"the main one\"><ebucore:genre typeLabel=\"Music\" typeLink=\"{GENRE}\" level=\"1\"/></ebucore:type>")), "{document}");
}

#[test]
fn every_kind_comes_back_from_a_document() {
    let folder = Folder::new("types-back");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for value in all() {
        store.add(TAKE, "types", &value, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "types"), all());
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &operator()).unwrap().0.added, 0);
    assert_eq!(found(&store, "children"), ["Children", "Children"]);
}

#[test]
fn many_values_in_one_element_are_read_and_what_is_lost_is_told() {
    let folder = Folder::new("types-many");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:type note="both"><e:genre typeLabel="Jazz" typeLink="https://terms.example/genre#1"/><e:genre typeLabel="typed by hand"/>
            <e:targetAudience typeLabel="All" typeLink="https://terms.example/audience#0" notRated="true"><e:targetRegion/></e:targetAudience></e:type>
        <e:type><dc:type>sound</dc:type></e:type></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "types"), [
        json!({"kind": "genre", "term": {"label": "Jazz", "link": "https://terms.example/genre#1"}}),
        json!({"kind": "targetAudience", "term": {"label": "All", "link": "https://terms.example/audience#0"}}),
    ]);
    let told = imported.not_read.join("\n");
    for part in ["type: not kept: note", "a genre is picked", "notRated, targetRegion", "a type with no genre"] {
        assert!(told.contains(part), "{part}\n{told}");
    }
}

#[test]
fn a_wrong_type_is_refused_with_its_reason() {
    let term = json!({"label": "Music", "link": GENRE});
    for (value, reason) in [
        (json!({"kind": "style", "term": term}), "kind is one of"),
        (json!({"kind": "genre"}), "missing field"),
        (json!({"kind": "genre", "term": {"label": "", "link": GENRE}}), "is empty"),
        (json!({"kind": "genre", "term": {"label": "Music", "link": "music"}}), "is not a link"),
        (json!({"kind": "genre", "term": term, "reason": "loud"}), "only an audience"),
        (json!({"kind": "genre", "term": term, "level": ""}), "is empty"),
        (json!({"kind": "targetAudience", "term": term, "system": {}}), "needs a label or a link"),
        (json!({"kind": "targetAudience", "term": term, "level": "1"}), "only a genre"),
        (json!({"kind": "genre", "term": term, "genre": "Music"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<ContentType>().check)(&value);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{value}: {result:?}");
    }
}
