// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One asset with a value of every data type: its document out, and back into another asset. Each type has its own round
//! trip in types/; here is what one type does to another.

use super::{check_schema, operator, values_of, Folder, EXPORT, TAKE};
use crate::types::DATA_TYPES;
use serde_json::{json, Value};

/// A person who agreed to be named, or not.
fn person(name: &str, agreed: bool) -> Value {
    let mut person = json!({"who": "person", "names": [{"text": name}], "link": format!("urn:person:{name}")});
    if agreed {
        person["agreed"] = json!(true);
    }
    person
}

/// Values of every data type. The ones with a position have holders of each kind, and the names of one type are inside
/// the elements of another: a title in a part, an identifier in a part and in a relation.
fn values() -> Vec<(&'static str, Value)> {
    let position = json!({"sample": 48_000, "sample_rate": 48_000});
    let range = json!({"sample": 96_000, "sample_rate": 48_000, "duration_samples": 480, "timecode": {"value": "10:00:02:00", "edit_rate": 25}});
    let timecode = json!({"sample": 0, "sample_rate": 48_000, "timecode": {"value": "10:00:00:00"}});
    let term = |label: &str| json!({"label": label, "link": format!("https://terms.example/{label}")});
    vec![
        ("titles", json!({"kind": "main", "texts": [{"language": "en", "text": "Winter"}, {"language": "fr", "text": "Hiver"}]})),
        ("identifiers", json!({"value": "HOUSE-1", "scheme": {"label": "house number"}})),
        ("people", json!({"kind": "contributor", "party": {"who": "person", "names": [{"text": "Named"}], "roles": [{"label": "Composer"}], "agreed": true}})),
        ("people", json!({"kind": "creator", "party": person("Hidden", false)})),
        ("subjects", json!({"kind": "subject", "texts": [{"language": "en", "text": "snow"}], "type": {"label": "tag"}, "attributor": person("Hidden", false)})),
        ("descriptions", json!({"texts": [{"language": "en", "text": "A concert"}], "type": {"label": "Synopsis"}, "attributor": person("Named", true)})),
        ("dates", json!({"kind": "issued", "dates": {"date": "2026-12-31", "time": "01:00:00-05:00"}, "broadcast_day": "2026-12-30"})),
        ("types", json!({"kind": "genre", "term": term("Music")})),
        ("sources", json!({"language": "en", "text": "Take 7"})),
        ("languages", json!({"language": "fr-CA", "on": {"kind": "track", "name": "2"}})),
        ("relations", json!({"relation": "isDerivedFrom", "target": {"asset": "019b7212-0000-7000-8000-000000000041"}})),
        ("relations", json!({"relation": "hasPart", "target": {"identifier": {"value": "HOUSE-2", "scheme": {"label": "house number"}}}})),
        ("coverage", json!({"places": [{"names": [{"text": "Studio A"}]}]})),
        ("versions", json!({"label": "Mix 2", "language": "en", "type": {"label": "mix revision"}})),
        ("events", json!({"kind": "event", "type": {"label": "cue"}, "names": [{"language": "en", "text": "Cue 1"}], "position": position})),
        ("events", json!({"kind": "event", "type": {"label": "tally"}, "position": range})),
        ("events", json!({"kind": "action", "type": {"label": "sings"}, "position": timecode, "agent": person("Hidden", false)})),
        ("parts", json!({"position": range, "titles": [{"language": "en", "text": "First half"}], "clip": "019b7212-0000-7000-8000-000000000042"})),
        ("parts", json!({"position": position, "type": {"label": "marker"}})),
        ("text_lines", json!({"text": "Bonsoir", "language": "fr", "position": range, "type": {"label": "caption"}, "agent": person("Named", true)})),
        ("text_lines", json!({"text": "too loud", "language": "en", "position": timecode, "agent": person("Hidden", false)})),
        ("equipment", json!({"kind": "microphone", "model": "R 1", "position": range, "agent": person("Hidden", false)})),
        ("equipment", json!({"kind": "equipment", "model": "M460"})),
    ]
}

/// Gives a value as it comes back: nobody has agreed, and a person who had not is gone. None: all of it stays.
fn as_it_comes_back(data_type: &str, mut value: Value) -> Option<Value> {
    let field = ["party", "attributor", "agent"].into_iter().find(|field| value.get(field).is_some());
    let Some(field) = field else { return Some(value) };
    if value[field].as_object_mut().unwrap().remove("agreed").is_none() && value[field]["who"] == "person" {
        if data_type == "people" {
            return None;
        }
        value.as_object_mut().unwrap().remove(field);
    }
    Some(value)
}

#[test]
fn a_document_with_every_data_type_comes_back_whole() {
    let folder = Folder::new("every-type");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for data_type in DATA_TYPES {
        assert!(values().iter().any(|(name, _)| *name == data_type.name), "{} has no value here: add one", data_type.name);
    }
    for (data_type, value) in values() {
        store.add(TAKE, data_type, &value, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains("Named") && !document.contains("Hidden"), "{document}");
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    for data_type in DATA_TYPES {
        let expected: Vec<Value> = values().into_iter().filter(|(name, _)| *name == data_type.name).filter_map(|(name, value)| as_it_comes_back(name, value)).collect();
        let mut back = values_of(&asset, data_type.name);
        if data_type.name == "identifiers" {
            // Its own UUID (Universally Unique Identifier), and that of the first asset.
            back.drain(..2);
        }
        assert_eq!(back, expected, "{}", data_type.name);
    }
    // Everything but the hidden creator, and the UUID of the first asset as an identifier of the second one.
    assert_eq!((imported.added, imported.known, &imported.not_read), (values().len(), 0, &vec![]));
    // The document of an asset adds nothing to it and changes nothing in it: each value is known, and its own UUID too.
    let before = store.asset(TAKE).unwrap();
    let (own, after) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!((own.added, own.known, own.not_read), (0, values().len(), vec![]));
    assert_eq!(after, before);
    // And the document of the second asset, where nobody has agreed, names nobody.
    let again = store.ebucore(EXPORT).unwrap();
    check_schema(&folder, &again);
    assert!(!again.contains("Named") && again.contains("Bonsoir"), "{again}");
}
