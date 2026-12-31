// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the whole document (WardBeckSystems/WBSps.ca-Site-building-tools#195).

use super::*;
use crate::types::people::Party;
use crate::{Error, Source};

const AUDIO: &[u8] = &[3; 300];
const PROVIDER: &str = "Example Archive & Library";

fn party(value: serde_json::Value) -> Party {
    serde_json::from_value(value).unwrap()
}

fn provider() -> Party {
    party(json!({"who": "organisation", "names": [{"text": PROVIDER}], "link": "https://example.org/archive"}))
}

/// Makes an asset with a file and a value of many data types.
pub(crate) fn full_asset(folder: &Folder) -> Store {
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, AUDIO, &[]);
    let store = folder.store();
    store.register_file(&path).unwrap();
    store.set_provider(Some(&provider())).unwrap();
    let measured = |value: f64, unit: &str| json!({"state": "measured", "value": value, "unit": unit});
    store.set_loudness(TAKE, &json!({
        "tool": {"name": "wbs-audio-profile", "version": "26.12.30", "engine": 1}, "standards": ["ITU-R BS.1770-4"], "audio_sha256": sha256(AUDIO),
        "measures": {"integrated_loudness": measured(-23.0, "LUFS"), "true_peak": {"state": "minus_infinity", "unit": "dBTP"}},
    })).unwrap();
    let event = |event_id: &str, time: &str| json!({
        "event_id": event_id, "name": "Concert", "date": "2026-12-31", "time": time, "schedule_date": "2026-12-30", "duration": "PT1H", "channel": {"name": "Two", "link": "https://example.org/two"}, "service": {"name": "Example Radio"},
        "regions": [{"label": "Canada"}], "first_showing": true, "format_id": format!("urn:uuid:{TAKE}#format"), "rights_ids": ["urn:example:rights:7"],
    });
    let mut as_run = event("urn:example:as-run:1", "00:03:00Z");
    as_run["related_event_ids"] = json!(["urn:example:plan:1"]);
    for (data_type, value) in [
        ("titles", main_title("fr-CA", "Nuit d’été")),
        ("titles", json!({"kind": "alternative", "texts": [{"text": "Night"}], "type": {"label": "Working Title"}})),
        ("identifiers", json!({"value": "HOUSE-1", "scheme": {"label": "house number"}})),
        ("rights", json!({"rights_id": "urn:example:rights:7", "texts": [{"language": "en", "text": "One broadcast"}], "holders": [{"who": "organisation", "names": [{"text": "Example Concerts"}]}], "territories": [{"label": "Canada"}], "dates": {"start_date": "2026-12-01"}, "may_leave": true})),
        ("publication_history", as_run),
        ("planning", event("urn:example:plan:1", "00:00:00Z")),
        ("ratings", json!({"kind": "score", "values": [{"text": "4"}], "scale": {"minimum": "1", "maximum": "5"}, "provider": {"who": "organisation", "names": [{"text": "Example Review"}]}})),
        ("ratings", json!({"kind": "audience", "values": [{"text": "14A"}], "system": "Example Film System"})),
    ] {
        store.add(TAKE, data_type, &value, &Edit::by_system(Source::of("operator"))).unwrap();
    }
    store
}

/// The "done when" of the issue: with `EBUCORE_SCHEMA`, the whole document is checked against ebucore.xsd.
#[test]
fn the_whole_document_has_its_version_date_identifier_and_provider_and_is_valid() {
    let folder = Folder::new("exchange");
    let store = full_asset(&folder);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let read = roxmltree::Document::parse(&document).unwrap();
    let main = read.root_element();
    assert_eq!(main.tag_name(), roxmltree::ExpandedName::from(("urn:ebu:metadata-schema:ebucore", "ebuCoreMain")));
    assert_eq!((main.attribute("version"), main.attribute("documentId")), (Some("1.10.1"), Some(format!("urn:uuid:{TAKE}").as_str())));
    assert_eq!(main.attribute("schema"), Some("https://www.ebu.ch/metadata/schemas/EBUCore/ebucore.xsd"));
    let changed_at = store.asset(TAKE).unwrap()["changed_at"].as_str().unwrap().to_string();
    assert_eq!(format!("{}T{}", main.attribute("dateLastModified").unwrap(), main.attribute("timeLastModified").unwrap()), changed_at);
    let provider = main.children().next_back().unwrap();
    assert_eq!((provider.tag_name().name(), provider.attribute("entityId")), ("metadataProvider", Some("https://example.org/archive")));
    assert_eq!(crate::xml::text_of(provider).as_deref(), Some(PROVIDER));
    // Every data type that has a value is in it, in elements that the schema knows.
    let core = main.children().next().unwrap();
    let mut names: Vec<_> = core.children().map(|child| child.tag_name().name()).collect();
    names.dedup();
    for name in ["title", "alternativeTitle", "identifier", "format", "rights", "publicationHistory", "planning", "rating", "audienceRating"] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
}

/// Tech 3293 §3.22: `format`, `hash`, `hashValue` and `hashFunction`.
#[test]
fn the_checksum_of_the_audio_is_in_the_format_and_a_document_of_other_audio_is_told() {
    let folder = Folder::new("exchange-checksum");
    let store = full_asset(&folder);
    let document = store.ebucore(TAKE).unwrap();
    let read = roxmltree::Document::parse(&document).unwrap();
    let hash = read.descendants().find(|node| node.tag_name().name() == "hash").unwrap();
    assert_eq!(hash.parent().unwrap().tag_name().name(), "format");
    let [value, function] = hash.children().collect::<Vec<_>>()[..] else { panic!("{document}") };
    assert_eq!((value.tag_name().name(), value.text()), ("hashValue", Some(sha256(AUDIO).as_str())));
    assert_eq!((function.tag_name().name(), function.attribute("typeLabel")), ("hashFunction", Some("SHA-256")));
    let told = |store: &Store, uuid: &str, document: &str| {
        let (imported, _) = store.import_ebucore(uuid, document, &operator()).unwrap();
        imported.not_read.into_iter().filter(|reason| reason.contains("hash") || reason.contains("rovider")).collect::<Vec<_>>()
    };
    assert!(told(&store, TAKE, &document).is_empty());
    assert_eq!(told(&store, TAKE, &document.replace(&sha256(AUDIO), &sha256(b"other"))), ["format: hash, which is not that of the audio of this asset"]);
    // Written as in the example of the standard, in capitals with spaces, it is the same.
    let spaced = sha256(AUDIO).to_uppercase().as_bytes().chunks(16).map(|part| String::from_utf8_lossy(part).to_string()).collect::<Vec<_>>().join(" ");
    assert!(told(&store, TAKE, &document.replace(&sha256(AUDIO), &spaced)).is_empty());
    let other = Folder::new("exchange-other");
    let other = other.store();
    other.register_asset(EXPORT).unwrap();
    assert_eq!(told(&other, EXPORT, &document), ["format: hash SHA-256, which cannot be compared", "metadataProvider: declare it as the source of the import"]);
    assert!(!other.ebucore(EXPORT).unwrap().contains("ebucore:hash"), "an asset without a checksum gives none, and none is taken from a document");
}

#[test]
fn the_provider_is_absent_until_it_is_declared_and_a_new_one_is_written_into_the_exports() {
    let folder = Folder::new("exchange-provider");
    let store = folder.store();
    let path = folder.0.join("export.wav");
    write_wave(&path, EXPORT, Some("export"), AUDIO, &[]);
    store.register_file(&path).unwrap();
    store.set_profile("interchange", &["titles".into()]).unwrap();
    store.set_file_profile(path.to_str().unwrap(), Some("interchange")).unwrap();
    while store.run_write_back().unwrap().is_some() {}
    let inside = || String::from_utf8_lossy(&std::fs::read(&path).unwrap()).to_string();
    assert!(!store.ebucore(EXPORT).unwrap().contains("metadataProvider") && !inside().contains("metadataProvider"));
    assert!(!inside().contains("ebucore:hash"), "the checksum goes with the technical format, which this profile does not have");
    store.set_provider(Some(&provider())).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert!(inside().contains("<ebucore:organisationName>Example Archive &amp; Library</ebucore:organisationName>"));
    assert_eq!(store.provider().unwrap(), Some(provider()));
    let person = party(json!({"who": "person", "names": [{"text": "A. Archivist"}]}));
    assert!(matches!(store.set_provider(Some(&person)), Err(Error::Refused(reason)) if reason.contains("agree to be named")));
    store.set_provider(Some(&Party { agreed: true, ..person })).unwrap();
    check_schema(&folder, &store.ebucore(EXPORT).unwrap());
    store.set_provider(None).unwrap();
    assert_eq!(store.provider().unwrap(), None);
}
