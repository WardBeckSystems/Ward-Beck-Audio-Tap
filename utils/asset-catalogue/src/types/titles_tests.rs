// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the titles (WardBeckSystems/WBSps.ca-Site-building-tools#171).

use super::*;
use crate::tests::{check_schema, found, operator, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A main and a working title, each in two languages, with every field that a title can have.
fn both() -> [Value; 2] {
    [
        json!({"kind": "main", "texts": [{"language": "en", "text": "Winter & snow"}, {"language": "fr-CA", "text": "L’hiver <en direct>"}], "note": "said \"live\"\nat the start"}),
        json!({
            "kind": "alternative",
            "texts": [{"language": "en", "text": "Snow project"}, {"language": "fr", "text": "Projet neige"}],
            "type": {"label": "Working Title", "definition": "In use until the premiere", "link": "https://www.ebu.ch/metadata/cs/ebu_TitleStatusCodeCS.xml#5", "source": "EBU", "namespace": "ebu", "language": "en", "thesaurus": "titles"},
            "status": {"label": "withdrawn"},
            "dates": {"start_date": "2026-11-01", "start_time": "09:00:00-05:00", "end_date": "2026-12-30", "end_time": "23:15:00Z", "period": "autumn"},
            "length": 24, "geographical_scope": "CA", "geographical_exclusion_scope": "US",
        }),
    ]
}

/// The "done when" of the issue.
#[test]
fn an_asset_holds_a_main_and_a_working_title_in_two_languages_and_exports_both() {
    let folder = Folder::new("titles");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for title in both() {
        store.add(TAKE, "titles", &title, &operator()).unwrap();
    }
    let titles = |asset: &Value| asset["entries"]["titles"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect::<Vec<_>>();
    assert_eq!(titles(&store.asset(TAKE).unwrap()), both());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in ["<ebucore:title note=", "<dc:title xml:lang=\"en\">Winter &amp; snow</dc:title>", "<dc:title xml:lang=\"fr-CA\">L’hiver &lt;en direct&gt;</dc:title>", "<ebucore:alternativeTitle typeLabel=\"Working Title\"", "statusLabel=\"withdrawn\" startDate=\"2026-11-01\"", "<dc:title xml:lang=\"fr\">Projet neige</dc:title>"] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    // The other way: another asset gets the same titles from the document, and a second time nothing.
    store.register_asset(EXPORT).unwrap();
    let edit = crate::Edit { source: crate::Source::of("import"), ..operator() };
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &edit).unwrap();
    assert_eq!(titles(&asset), both());
    assert_eq!(asset["entries"]["titles"][0]["source"]["kind"], "import");
    assert!(!imported.not_read.iter().any(|reason| reason.contains("itle")), "{imported:?}");
    let (again, asset) = store.import_ebucore(EXPORT, &document, &edit).unwrap();
    assert_eq!((again.added, titles(&asset)), (0, both().to_vec()));
}

#[test]
fn a_title_is_found_by_each_language_its_type_and_its_note() {
    let folder = Folder::new("titles-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for title in both() {
        store.add(TAKE, "titles", &title, &operator()).unwrap();
    }
    for (words, text) in [("snow project", "Snow project"), ("neige", "Projet neige"), ("working", "Working Title")] {
        assert_eq!(found(&store, words), [text]);
    }
    assert_eq!(found(&store, "live").len(), 1);
}

#[test]
fn a_wrong_title_is_refused_with_its_reason() {
    let texts = json!([{"language": "en", "text": "One"}]);
    for (title, reason) in [
        (json!({"kind": "main", "texts": []}), "needs a text"),
        (json!({"kind": "main", "texts": [{"text": " "}]}), "is empty"),
        (json!({"kind": "main", "texts": [{"text": "bell \u{7}"}]}), "control character"),
        (json!({"kind": "main", "texts": [{"language": "english language", "text": "One"}]}), "not a language tag"),
        (json!({"kind": "main", "texts": [{"language": "en", "text": "One"}, {"language": "EN", "text": "Two"}]}), "two texts in the language EN"),
        (json!({"kind": "main", "texts": texts, "status": {"label": "final"}}), "only an alternative title has a status"),
        (json!({"kind": "alternative", "texts": texts, "type": {"definition": "x"}}), "needs a label or a link"),
        (json!({"kind": "alternative", "texts": texts, "type": {"link": "no link"}}), "is not a link"),
        (json!({"kind": "alternative", "texts": texts, "dates": {"start_date": "2026-02-29"}}), "not in the form"),
        (json!({"kind": "alternative", "texts": texts, "dates": {"start_time": "25:00:00"}}), "not in the form"),
        (json!({"kind": "alternative", "texts": texts, "dates": {"start_date": "2026-12-30", "end_date": "2026-12-01"}}), "ends before it starts"),
        (json!({"kind": "alternative", "texts": texts, "dates": {}}), "needs a date"),
        (json!({"kind": "main", "texts": texts, "length": 0}), "1 or more"),
        (json!({"kind": "main", "texts": texts, "language": "en"}), "unknown field"),
        (json!({"kind": "first", "texts": texts}), "unknown variant"),
    ] {
        let result = (crate::DataType::of::<Title>().check)(&title);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.starts_with("titles: ") && told.contains(reason)), "{title}: {result:?}");
    }
}

#[test]
fn a_document_of_an_older_ebucore_is_read_and_its_language_goes_down() {
    let folder = Folder::new("titles-older");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebuCore_2014" xmlns:dc="http://purl.org/dc/elements/1.1/" xml:lang="de">
        <coreMetadata><title><dc:title>Winterreise</dc:title></title><title/><creator/><rights/></coreMetadata></ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(asset["entries"]["titles"][0]["value"], json!({"kind": "main", "texts": [{"language": "de", "text": "Winterreise"}]}));
    assert_eq!(asset["entries"]["titles"].as_array().unwrap().len(), 1);
    assert!(imported.not_read.contains(&"titles: a title needs a text".to_string()), "{imported:?}");
    let refused = |text: &str| assert!(matches!(store.import_ebucore(TAKE, text, &operator()), Err(crate::Error::Refused(_))), "{text}");
    refused("<!DOCTYPE a [<!ENTITY b \"c\">]><a>&b;</a>");
    refused("<ebuCoreMain><coreMetadata/></ebuCoreMain>");
    refused("a letter");
}
