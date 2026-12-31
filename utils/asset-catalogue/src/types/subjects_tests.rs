// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the subjects and tags (WardBeckSystems/WBSps.ca-Site-building-tools#174). Every name is invented.

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

fn tag(word: &str, attributor: Value) -> Value {
    json!({"kind": "subject", "texts": [{"language": "en", "text": word}], "type": {"label": "tag"}, "attributor": attributor})
}

fn person(agreed: bool) -> Value {
    let mut person = json!({"who": "person", "names": [{"text": "Testa Tagger"}]});
    if agreed {
        person["agreed"] = json!(true);
    }
    person
}

/// Two tags of a person and one of an organisation, a subject with every field, a topic and a theme.
fn all() -> Vec<Value> {
    vec![
        tag("winter", person(true)),
        tag("snow & ice", person(false)),
        tag("season", json!({"who": "organisation", "names": [{"text": "Test Radio"}], "link": "https://radio.example/"})),
        json!({
            "kind": "subject", "texts": [{"language": "en", "text": "Tennis"}, {"language": "fr", "text": "Le tennis"}], "link": "https://terms.example/sport#tennis",
            "definitions": [{"language": "en", "text": "The sport, not the elbow"}], "type": {"label": "Sports", "source": "terms.example"}, "note": "second half",
        }),
        json!({"kind": "topic", "type": {"label": "Weather", "link": "https://terms.example/topic#7"}, "note": "main"}),
        json!({"kind": "theme", "type": {"label": "Solidarity", "link": "https://terms.example/theme#3"}, "attributor": person(true)}),
    ]
}

/// The "done when" of the issue.
#[test]
fn tags_keep_their_author_and_survive_export() {
    let folder = Folder::new("subjects");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for subject in all() {
        store.add(TAKE, "subjects", &subject, &operator()).unwrap();
    }
    assert_eq!(values_of(&store.asset(TAKE).unwrap(), "subjects"), all());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let author = "<ebucore:attributor><ebucore:contactDetails><ebucore:name>Testa Tagger</ebucore:name></ebucore:contactDetails></ebucore:attributor>";
    for part in [
        format!("<ebucore:subject typeLabel=\"tag\"><dc:subject xml:lang=\"en\">winter</dc:subject>{author}</ebucore:subject>"),
        // This author did not agree to be named: the tag goes alone.
        "<ebucore:subject typeLabel=\"tag\"><dc:subject xml:lang=\"en\">snow &amp; ice</dc:subject></ebucore:subject>".into(),
        "<ebucore:subjectCode>https://terms.example/sport#tennis</ebucore:subjectCode>".into(),
        "<ebucore:topic typeLabel=\"Weather\" typeLink=\"https://terms.example/topic#7\" note=\"main\"/>".into(),
    ] {
        assert!(document.contains(&part), "{part}\n{document}");
    }
    // The author comes back with the tag. That the person agreed is declared again by a person.
    let mut expected = all();
    for position in [0, 5] {
        expected[position]["attributor"] = person(false);
    }
    expected[1].as_object_mut().unwrap().remove("attributor");
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "subjects"), expected);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert!(!store.ebucore(EXPORT).unwrap().contains("Testa"));
    // Its own document changes nothing: every tag still has its author.
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!((imported.added, values_of(&asset, "subjects")), (0, all()));
}

#[test]
fn the_same_tag_of_two_people_is_two_tags() {
    let folder = Folder::new("subjects-two");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let other = json!({"who": "person", "names": [{"text": "Testo Other"}]});
    for attributor in [person(false), other] {
        store.add(TAKE, "subjects", &tag("winter", attributor), &operator()).unwrap();
    }
    assert_eq!(found(&store, "winter"), ["winter", "winter"]);
    assert!(store.add(TAKE, "subjects", &tag("winter", person(false)), &operator()).is_err());
}

#[test]
fn a_subject_is_found_by_its_words_and_its_term() {
    let folder = Folder::new("subjects-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for subject in all() {
        store.add(TAKE, "subjects", &subject, &operator()).unwrap();
    }
    for (words, text) in [("le tennis", "Le tennis"), ("weather", "Weather"), ("solidarity", "Solidarity"), ("elbow", "The sport, not the elbow"), ("second", "second half")] {
        assert_eq!(found(&store, words), [text]);
    }
}

#[test]
fn a_wrong_subject_is_refused_with_its_reason() {
    let texts = json!([{"text": "winter"}]);
    for (subject, reason) in [
        (json!({"kind": "subject"}), "needs a text or a link"),
        (json!({"kind": "subject", "texts": [{"text": ""}]}), "is empty"),
        (json!({"kind": "subject", "texts": texts, "definitions": [{"text": " "}]}), "is empty"),
        (json!({"kind": "subject", "link": "winter"}), "is not a link"),
        (json!({"kind": "subject", "texts": texts, "type": {}}), "needs a label or a link"),
        (json!({"kind": "subject", "texts": texts, "attributor": {"who": "person", "names": []}}), "needs a name"),
        (json!({"kind": "subject", "texts": texts, "note": ""}), "is empty"),
        (json!({"kind": "topic", "texts": texts}), "in its type"),
        (json!({"kind": "theme"}), "needs its type"),
        (json!({"kind": "tag", "texts": texts}), "unknown variant"),
        (json!({"kind": "subject", "texts": texts, "tagger": "me"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Subject>().check)(&subject);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{subject}: {result:?}");
    }
}
