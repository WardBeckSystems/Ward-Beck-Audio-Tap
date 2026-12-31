// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the people and organisations (WardBeckSystems/WBSps.ca-Site-building-tools#173). Every name is invented.

use super::*;
use crate::tests::{check_schema, found, operator, values_of, write_wave, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

const PERFORMER: &str = "https://www.ebu.ch/metadata/cs/ebu_RoleCodeCS.xml#25.8";

/// A performer with a display name and a name for print. `agreed`: the performer agreed to be named.
fn performer(agreed: bool) -> Value {
    let mut party = json!({
        "who": "person", "link": "urn:uuid:019b7212-0000-7000-8000-0000000000aa",
        "names": [{"text": "Testa <Display>", "type": {"label": "Display name"}}, {"language": "fr", "text": "Testa Imprimée", "type": {"label": "Print name"}}],
        "roles": [{"label": "Artist / Performer", "link": PERFORMER}, {"label": "Composer"}],
    });
    if agreed {
        party["agreed"] = json!(true);
    }
    json!({"kind": "contributor", "party": party})
}

fn orchestra() -> Value {
    json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Testing Orchestra"}], "type": {"label": "orchestra"}, "agreed": true}})
}

fn publisher() -> Value {
    json!({"kind": "publisher", "party": {"who": "organisation", "names": [{"language": "en", "text": "Test Radio"}], "type": {"label": "Broadcaster", "link": "https://www.ebu.ch/metadata/cs/ebu_OrganisationTypeCodeCS.xml#22"}, "link": "https://radio.example/"}})
}

/// The "done when" of the issue.
#[test]
fn a_performer_exports_as_contributor_with_a_role_and_nothing_personal_leaves_undeclared() {
    let folder = Folder::new("people");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let asset = store.add(TAKE, "people", &performer(false), &operator()).unwrap();
    let entry = &asset["entries"]["people"][0];
    // Kept and shown here, and in no document.
    assert_eq!((&entry["value"], &entry["may_leave"]), (&performer(false), &json!(false)));
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for personal in ["Testa", "contributor", "Performer", "0000000000aa"] {
        assert!(!document.contains(personal), "{personal}\n{document}");
    }
    let asset = store.change(TAKE, entry["entry_id"].as_i64().unwrap(), &performer(true), &operator()).unwrap();
    assert_eq!(asset["entries"]["people"][0]["may_leave"], true);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let contributor = "<ebucore:contributor entityId=\"urn:uuid:019b7212-0000-7000-8000-0000000000aa\"><ebucore:contactDetails><ebucore:name typeLabel=\"Display name\">Testa &lt;Display&gt;</ebucore:name>";
    for part in [contributor, "<ebucore:name xml:lang=\"fr\" typeLabel=\"Print name\">Testa Imprimée</ebucore:name>", &format!("<ebucore:role typeLabel=\"Artist / Performer\" typeLink=\"{PERFORMER}\"/>")] {
        assert!(document.contains(part), "{part}\n{document}");
    }
}

#[test]
fn people_come_back_from_a_document_and_must_be_declared_again() {
    let folder = Folder::new("people-back");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for person in [performer(true), orchestra(), publisher()] {
        store.add(TAKE, "people", &person, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    let mut undeclared = orchestra();
    undeclared["party"].as_object_mut().unwrap().remove("agreed");
    assert_eq!(values_of(&asset, "people"), [performer(false), undeclared, publisher()]);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    let again = store.ebucore(EXPORT).unwrap();
    assert!(again.contains("Test Radio") && !again.contains("Testa") && !again.contains("Orchestra"), "{again}");
    // The document of an asset adds nothing to that asset, and takes no declaration back.
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!((imported.added, values_of(&asset, "people")), (0, vec![performer(true), orchestra(), publisher()]));
}

#[test]
fn a_name_goes_into_an_export_file_when_it_is_declared_and_out_when_that_is_taken_back() {
    let folder = Folder::new("people-file");
    let store = folder.store();
    let path = folder.0.join("export.wav");
    write_wave(&path, EXPORT, Some("export"), &[1, 2, 3], &[]);
    store.register_file(&path).unwrap();
    store.set_profile("names", &["people".into()]).unwrap();
    store.set_file_profile(path.to_str().unwrap(), Some("names")).unwrap();
    let asset = store.add(EXPORT, "people", &performer(false), &operator()).unwrap();
    let entry = asset["entries"]["people"][0]["entry_id"].as_i64().unwrap();
    let file_after = |agreed: bool| {
        store.change(EXPORT, entry, &performer(agreed), &operator()).unwrap();
        assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("Testa")
    };
    assert_eq!([false, true, false].map(file_after), [false, true, false]);
}

#[test]
fn a_person_is_found_by_name_and_by_role() {
    let folder = Folder::new("people-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.add(TAKE, "people", &performer(false), &operator()).unwrap();
    assert_eq!(found(&store, "imprimee"), ["Testa Imprimée"]);
    assert_eq!(found(&store, "performer"), ["Artist / Performer"]);
}

#[test]
fn a_wrong_person_is_refused_with_its_reason() {
    let names = json!([{"text": "Testa"}]);
    let roles = json!([{"label": "Composer"}]);
    for (person, reason) in [
        (json!({"kind": "contributor", "party": {"who": "person", "names": names}}), "needs a role"),
        (json!({"kind": "creator", "party": {"who": "person", "names": []}}), "needs a name"),
        (json!({"kind": "creator", "party": {"who": "person", "names": [{"text": ""}]}}), "is empty"),
        (json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Testa", "language": "?"}]}}), "not a language tag"),
        (json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Testa", "type": {}}]}}), "needs a label or a link"),
        (json!({"kind": "creator", "party": {"who": "person", "names": names, "type": {}}}), "needs a label or a link"),
        (json!({"kind": "contributor", "party": {"who": "person", "names": names, "roles": [{}]}}), "needs a label or a link"),
        (json!({"kind": "creator", "party": {"who": "person", "names": names, "link": "17"}}), "is not a link"),
        (json!({"kind": "creator", "party": {"who": "organisation", "names": names, "agreed": true}}), "only for a person"),
        (json!({"kind": "creator", "party": {"who": "person", "names": names, "agreed": "yes"}}), "invalid type"),
        (json!({"kind": "contributor", "party": {"who": "person", "names": names, "roles": roles, "birth_date": "2000-01-01"}}), "unknown field"),
        (json!({"kind": "singer", "party": {"who": "person", "names": names}}), "unknown variant"),
    ] {
        let result = (crate::DataType::of::<Person>().check)(&person);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{person}: {result:?}");
    }
}

#[test]
fn the_parts_of_a_name_are_kept_and_what_is_lost_is_told_without_its_value() {
    let folder = Folder::new("people-parts");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore"><e:coreMetadata>
        <e:contributor entityId="17"><e:contactDetails contactId="urn:x:17"><e:givenName>Testa</e:givenName><e:familyName>Person</e:familyName><e:birthDate>2000-01-01</e:birthDate></e:contactDetails>
            <e:organisationDetails><e:organisationName>Secret Agency</e:organisationName></e:organisationDetails><e:role typeLabel="Composer" costCentre="4711"/></e:contributor>
        <e:creator><e:role typeLabel="Author"/></e:creator></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    let term = |label: &str, number: u8| json!({"label": label, "link": format!("https://www.ebu.ch/metadata/cs/ebu_NameTypeCS.xml#{number}")});
    let names = json!([{"text": "Testa", "type": term("Given Name", 2)}, {"text": "Person", "type": term("Family Name", 4)}]);
    assert_eq!(values_of(&asset, "people"), [json!({"kind": "contributor", "party": {"who": "person", "names": names, "link": "urn:x:17", "roles": [{"label": "Composer"}]}})]);
    let told = imported.not_read.join("\n");
    for part in ["a second person or organisation", "birthDate", "costCentre", "entityId is not a link", "no person and no organisation"] {
        assert!(told.contains(part), "{part}\n{told}");
    }
    for personal in ["Testa", "2000", "Secret", "4711", "17"] {
        assert!(!told.contains(personal), "{personal}\n{told}");
    }
}
