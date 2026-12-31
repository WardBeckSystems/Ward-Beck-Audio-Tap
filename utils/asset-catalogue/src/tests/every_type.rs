// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One asset with a value of every data type: its document out, and back into another asset. Each type has its own round
//! trip in types/; here is what one type does to another.

use crate::holds::HISTORIES;
use super::{check_schema, declared, operator, privileged, values_of, Folder, EXPORT, TAKE};
use crate::types::DATA_TYPES;
use crate::Store;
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
pub(crate) fn values() -> Vec<(&'static str, Value)> {
    let position = json!({"sample": 48_000, "sample_rate": 48_000});
    let range = json!({"sample": 96_000, "sample_rate": 48_000, "duration_samples": 480, "timecode": {"value": "10:00:02:00", "edit_rate": 25}});
    let timecode = json!({"sample": 0, "sample_rate": 48_000, "timecode": {"value": "10:00:00:00"}});
    let reading = |value: f64, unit: &str| json!({"state": "measured", "value": value, "unit": unit});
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
        ("audio_definition_model", json!({"programme": {"name": "News", "language": "en"}, "sources": [
            {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [2, 1]}}, "dialogue": "music"},
            {"name": "Guest", "audio": {"object": {"track": 5, "position": {"azimuth": -30.0, "elevation": 0.0}}}, "performer": {"name": "Hidden"}, "role": "host", "language": "fr", "dialogue": "commentary"},
            {"name": "Effects", "audio": {"object": {"track": 7, "position": {"right": 0.5, "front": 1.0}}}},
        ]})),
        ("formats", json!({"format_id": "urn:example:format:1", "container": {"name": "WAVE"}, "audio": {"name": "PCM", "sampling_rate": 48_000, "channels": 2}, "duration": {"units": 96_480, "rate": 48_000}})),
        ("loudness", json!({"integrated_loudness": reading(-23.0, "LUFS"), "loudness_range": reading(4.5, "LU"), "true_peak": {"state": "minus_infinity", "unit": "dBTP"}, "maximum_momentary": reading(-20.5, "LUFS"), "maximum_short_term": reading(-21.0, "LUFS"), "standards": ["ITU-R BS.1770-4"]})),
        ("rights", json!({"rights_id": "urn:example:rights:1", "holders": [{"who": "organisation", "names": [{"text": "Concerts"}]}, person("Named", true)], "territories": [{"label": "Canada"}], "may_leave": true})),
        ("rights", json!({"rights_id": "urn:example:rights:2", "holders": [person("Hidden", false)], "may_leave": true})),
        ("rights", json!({"rights_id": "urn:example:rights:3", "note": "Hidden"})),
        ("publication_history", json!({"event_id": "urn:example:run:1", "date": "2026-12-31", "time": "00:03:00Z", "channel": {"name": "Two"}, "format_id": "urn:example:format:1", "rights_ids": ["urn:example:rights:1"]})),
        ("planning", json!({"event_id": "urn:example:plan:1", "date": "2026-12-31", "time": "00:00:00Z", "schedule_date": "2026-12-30", "channel": {"name": "Two"}})),
        ("ratings", json!({"kind": "score", "values": [{"text": "4"}], "scale": {"minimum": "1", "maximum": "5"}, "provider": person("Named", true)})),
        ("ratings", json!({"kind": "score", "values": [{"text": "1"}], "scale": {"minimum": "1", "maximum": "5"}, "provider": person("Hidden", false)})),
        ("ratings", json!({"kind": "audience", "values": [{"text": "14A"}], "system": "Example Film System"})),
        ("lifecycle", json!({"number": 1, "state": "approved", "why": "Hidden"})),
        ("holds", json!({"hold": "019b7212-0000-7000-8000-000000000043", "event": "placed", "why": "Hidden"})),
        ("music", json!({"tempo": 120.0, "key": {"tonic": "Bb", "mode": "major"}, "note": "Hidden"})),
    ]
}

/// Gives rights as they come back: they are private again. None: they stay.
fn rights_as_they_come_back(mut value: Value) -> Option<Value> {
    value.as_object_mut().unwrap().remove("may_leave")?;
    for holder in value["holders"].as_array_mut().unwrap() {
        if holder.as_object_mut().unwrap().remove("agreed").is_none() && holder["who"] == "person" {
            return None;
        }
    }
    Some(value)
}

/// Gives a value as it comes back: nobody has agreed, and a person who had not is gone. None: all of it stays.
fn as_it_comes_back(data_type: &str, mut value: Value) -> Option<Value> {
    if ["lifecycle", "holds", "music"].contains(&data_type) {
        return None;
    }
    if data_type == "rights" {
        return rights_as_they_come_back(value);
    }
    if data_type == "audio_definition_model" {
        // A document has no performer and no role: their tags are not in its schema.
        for source in value["sources"].as_array_mut().unwrap() {
            source.as_object_mut().unwrap().remove("performer");
            source.as_object_mut().unwrap().remove("role");
        }
    }
    let field = ["party", "attributor", "agent", "provider"].into_iter().find(|field| value.get(field).is_some());
    let Some(field) = field else { return Some(value) };
    if value[field].as_object_mut().unwrap().remove("agreed").is_none() && value[field]["who"] == "person" {
        // Without the person these two would say nothing, or mislead.
        if ["people", "ratings"].contains(&data_type) {
            return None;
        }
        value.as_object_mut().unwrap().remove(field);
    }
    Some(value)
}

/// Imports the document as a privileged action, which may set every tier. Gives how many values were added, and what was not read.
fn import(store: &Store, uuid: &str, document: &str) -> (usize, Vec<String>) {
    let (imported, _) = store.import_ebucore(uuid, document, &privileged("import")).unwrap();
    (imported.added, imported.not_read)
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
    // The hold comes last: it closes everything else.
    let (holds, others): (Vec<_>, Vec<_>) = values().into_iter().partition(|(name, _)| *name == "holds");
    for (data_type, value) in others.into_iter().chain(holds) {
        let edit = if HISTORIES.contains(&data_type) { crate::Edit::by_system(crate::Source::of("operator")) } else { privileged("operator") };
        store.add(TAKE, data_type, &value, &edit).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains("Named") && !document.contains("Hidden"), "{document}");
    let linked = store.ebucore_linked_data(TAKE).unwrap();
    assert!(linked.contains("Named") && !linked.contains("Hidden"), "{linked}");
    // TAKE gets the document back too, further down, and nothing is written to it while it is held.
    store.lift_hold("019b7212-0000-7000-8000-000000000043", &declared("settled"), |_| Ok(())).unwrap();
    let (added, not_read) = import(&store, EXPORT, &document);
    let asset = store.asset(EXPORT).unwrap();
    for data_type in DATA_TYPES {
        let expected: Vec<Value> = values().into_iter().filter(|(name, _)| *name == data_type.name).filter_map(|(name, value)| as_it_comes_back(name, value)).collect();
        let mut back = values_of(&asset, data_type.name);
        if data_type.name == "identifiers" {
            // Its own UUID (Universally Unique Identifier), and that of the first asset.
            back.drain(..2);
        }
        assert_eq!(back, expected, "{}", data_type.name);
    }
    // Everything that left, and the UUID of the first asset as an identifier of the second one.
    let left = values().into_iter().filter_map(|(name, value)| as_it_comes_back(name, value)).count();
    assert_eq!((left, added, not_read), (values().len() - 7, left + 1, vec![]));
    // The document of an asset adds nothing to it and changes nothing in it: each value is known.
    let before = store.asset(TAKE).unwrap();
    assert_eq!(import(&store, TAKE, &document), (0, vec![]));
    assert_eq!(store.asset(TAKE).unwrap(), before);
    // And the document of the second asset, where nobody has agreed, names nobody.
    let again = store.ebucore(EXPORT).unwrap();
    check_schema(&folder, &again);
    assert!(!again.contains("Named") && again.contains("Bonsoir"), "{again}");
}

/// Puts `inside` in the metadata of a document.
fn document_with(namespaces: &str, inside: &str) -> String {
    format!("<ebuCoreMain xmlns='urn:ebu:metadata-schema:ebucore' xmlns:dc='http://purl.org/dc/elements/1.1/'{namespaces}><coreMetadata>{inside}</coreMetadata></ebuCoreMain>")
}

/// Each of these held up the catalogue or filled the memory, and the parts inside each other ended the program.
#[test]
fn a_document_without_measure_is_refused() {
    let folder = Folder::new("without-measure");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let start = "<partStartTime><editUnitNumber editRate='48000'>1</editUnitNumber></partStartTime>";
    let parts = format!("{}<textLine/>{}", format!("<part>{start}").repeat(20_000), "</part>".repeat(20_000));
    let namespaces: String = (0..1_001).map(|number| format!(" xmlns:n{number}='urn:n'")).collect();
    let titles: String = (0..10_001).map(|number| format!("<title><dc:title>Title {number}</dc:title></title>")).collect();
    let languages: String = (0..201).map(|number| format!("<dc:title xml:lang='en-x-n{number}'>Title</dc:title>")).collect();
    for (document, reason) in [(document_with("", &parts), "inside each other"), (document_with(&namespaces, ""), "namespaces"), (document_with("", &titles), "10000 values")] {
        let told = store.import_ebucore(TAKE, &document, &operator()).unwrap_err().to_string();
        assert!(told.contains(reason), "{told}");
    }
    let (imported, _) = store.import_ebucore(TAKE, &document_with("", &format!("<title>{languages}</title>")), &operator()).unwrap();
    assert!(imported.added == 0 && imported.not_read.iter().any(|told| told.contains("more than 200 texts")), "{:?}", imported.not_read);
}

/// The same value two times in one document is added one time, and thousands of values do not take minutes.
#[test]
fn a_large_document_is_imported_once_and_soon() {
    let folder = Folder::new("large-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let titles: String = (0..4_000).map(|number| format!("<title><dc:title>Title {}</dc:title></title>", number / 2)).collect();
    let started = std::time::Instant::now();
    let (imported, _) = store.import_ebucore(TAKE, &document_with("", &titles), &operator()).unwrap();
    assert_eq!((imported.added, imported.known), (2_000, 2_000), "{:?}", imported.not_read.first());
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
}
