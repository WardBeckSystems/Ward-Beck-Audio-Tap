// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the rights (WardBeckSystems/WBSps.ca-Site-building-tools#185). That a publication names them is tested
//! with the publications (#187).

use super::*;
use crate::tests::{check_schema, found, operator, write_wave, Folder, EXPORT, TAKE};
use crate::{Edit, Error, Source};
use serde_json::{json, Value};

const RIGHTS_ID: &str = "urn:example:rights:radio-canada-2026";

/// Rights with every field, that may leave.
fn full() -> Value {
    json!({
        "rights_id": RIGHTS_ID,
        "type": {"label": "Broadcast right", "link": "https://www.ebu.ch/metadata/cs/ebu_RightsTypeCodeCS.xml"},
        "texts": [{"language": "en", "text": "Two broadcasts & one repeat"}, {"language": "fr-CA", "text": "Deux diffusions"}],
        "link": "https://example.org/contracts/7",
        "holders": [{"who": "organisation", "names": [{"text": "Example Concerts"}], "link": "https://example.org/concerts"}, {"who": "person", "names": [{"text": "A. Composer"}], "agreed": true}],
        "copyright_statement": [{"language": "en", "text": "© 2026 Example Concerts"}],
        "exploitation_issues": [{"text": "Not on demand"}],
        "disclaimer": [{"language": "en", "text": "The views are those of the speakers"}],
        "territories": [{"label": "Canada"}, {"label": "France"}],
        "dates": {"start_date": "2026-12-01", "end_date": "2027-11-30"},
        "clearance_flag": true,
        "processing_restriction": {"is_restricted": true, "restrictions": "no denoising"},
        "format_ids": ["urn:example:format:1", "urn:example:format:2"],
        "note": "see the letter of May",
        "may_leave": true,
    })
}

fn system() -> Edit {
    Edit::by_system(Source::of("import"))
}

fn values(asset: &Value) -> Vec<Value> {
    asset["entries"]["rights"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

#[test]
fn rights_with_their_territory_and_dates_go_to_ebucore_and_back() {
    let folder = Folder::new("rights");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    assert_eq!(values(&store.add(TAKE, "rights", &full(), &system()).unwrap()), [full()]);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in [&format!("rightsID=\"{RIGHTS_ID}\""), "<ebucore:PeriodOfTime startDate=\"2026-12-01\" endDate=\"2027-11-30\"/>", "<ebucore:country typeLabel=\"Canada\"/>", "formatIDRefs=\"urn:example:format:1 urn:example:format:2\""] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &system()).unwrap();
    // What comes from a document is private again, and so is the person in it.
    let mut private = full();
    private.as_object_mut().unwrap().remove("may_leave");
    private["holders"][1].as_object_mut().unwrap().remove("agreed");
    assert_eq!(values(&asset), [private]);
    assert!(!imported.not_read.iter().any(|reason| reason.contains("rights")), "{imported:?}");
    assert_eq!(found(&store, "diffusions").len(), 2);
}

#[test]
fn rights_are_private_until_they_are_declared_and_so_is_each_person() {
    let folder = Folder::new("rights-private");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let mut undeclared = full();
    undeclared.as_object_mut().unwrap().remove("may_leave");
    let mut with_person = full();
    with_person["holders"][1]["agreed"] = json!(false);
    for rights in [undeclared, with_person] {
        let asset = store.add(TAKE, "rights", &rights, &system()).unwrap();
        assert_eq!(asset["entries"]["rights"].as_array().unwrap().last().unwrap()["may_leave"], false);
    }
    let document = store.ebucore(TAKE).unwrap();
    assert!(!document.contains("ebucore:rights") && !document.contains("Composer") && !document.contains(RIGHTS_ID), "{document}");
}

#[test]
fn rights_are_not_edited_by_a_person_nor_taken_from_a_file_nor_written_into_one() {
    let folder = Folder::new("rights-file");
    let store = folder.store();
    let path = folder.0.join("export.wav");
    let tags = format!("<e:ebuCoreMain xmlns:e=\"urn:ebu:metadata-schema:ebucore\" writingLibraryName=\"Ward-Beck Audio Tap\"><e:coreMetadata><e:rights rightsID=\"{RIGHTS_ID}\"/></e:coreMetadata></e:ebuCoreMain>");
    write_wave(&path, EXPORT, Some("export"), &[1; 30], &[(b"axml", tags.as_bytes())]);
    let asset = store.register_file(&path).unwrap();
    assert!(values(&asset).is_empty(), "the tags of the file are not believed");
    let refused = |result: crate::Result<Value>, reason: &str| assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{reason}: {result:?}");
    refused(store.add(EXPORT, "rights", &full(), &operator()), "the rights tier cannot be edited");
    refused(store.add(EXPORT, "rights", &full(), &Edit::by_system(Source::of("file"))), "never taken from a file");
    let (imported, asset) = store.import_ebucore(EXPORT, &tags, &Edit::by_system(Source::of("file"))).unwrap();
    assert!(values(&asset).is_empty() && imported.not_read.contains(&"rights: never taken from a file".to_string()), "{imported:?}");
    refused(store.set_profile("interchange", &["titles".into(), "rights".into()]).map(|()| json!(null)), "goes into no file");
    store.add(EXPORT, "rights", &full(), &system()).unwrap();
    store.set_profile("interchange", &["titles".into()]).unwrap();
    store.set_file_profile(path.to_str().unwrap(), Some("interchange")).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("rights"));
}

#[test]
fn wrong_rights_are_refused_and_what_a_document_has_more_is_told() {
    let with = |change: &dyn Fn(&mut Value)| {
        let mut rights = full();
        change(&mut rights);
        rights
    };
    for (rights, reason) in [
        (json!({"note": "no identifier"}), "need their identifier"),
        (with(&|rights| rights["rights_id"] = json!("contract 7")), "is not a link"),
        (with(&|rights| rights["holders"][0] = json!({"who": "person"})), "needs a name or a link"),
        (with(&|rights| rights["holders"][0]["person"] = json!("B")), "unknown field"),
        (with(&|rights| rights["holders"][0]["agreed"] = json!(true)), "only for a person"),
        (with(&|rights| rights["territories"][0] = json!({"definition": "x"})), "needs a label or a link"),
        (with(&|rights| rights["dates"] = json!({"start_date": "2027-01-01", "end_date": "2026-01-01"})), "ends before it starts"),
        (with(&|rights| rights["format_ids"] = json!(["urn:a:1", "urn:a:1"])), "twice"),
        (with(&|rights| rights["texts"][0]["text"] = json!("")), "is empty"),
        (with(&|rights| rights["allowed"] = json!(true)), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Rights>().check)(&rights);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{reason}: {result:?}");
    }
    let folder = Folder::new("rights-more");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = format!(
        r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata><rights/><rights rightsID="{RIGHTS_ID}"><rightsHolder><contactDetails><name>A</name><birthDate>1970-01-01</birthDate></contactDetails></rightsHolder>
        <coverage><spatial><location><name>The north</name></location></spatial></coverage><contactDetails><name>B</name></contactDetails></rights></coreMetadata></ebuCoreMain>"#
    );
    let (imported, asset) = store.import_ebucore(TAKE, &document, &system()).unwrap();
    assert_eq!(values(&asset), [json!({"rights_id": RIGHTS_ID, "holders": [{"who": "person", "names": [{"text": "A"}]}]})]);
    for told in ["rights: not kept: contactDetails", "rights: coverage: not kept: name", "rightsHolder: not kept: birthDate"] {
        assert!(imported.not_read.contains(&told.to_string()), "{told}: {imported:?}");
    }
    assert!(imported.not_read.iter().any(|reason| reason.contains("need their identifier")), "{imported:?}");
}
