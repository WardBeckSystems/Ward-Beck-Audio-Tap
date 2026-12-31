// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the coverage (WardBeckSystems/WBSps.ca-Site-building-tools#184).

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// The venue and the period of a recording, and a coverage with every field that one can have.
fn all() -> Vec<Value> {
    vec![
        json!({
            "places": [{"names": [{"text": "Studio A"}], "type": {"label": "Production", "link": "https://www.ebu.ch/metadata/cs/ebu_LocationTypeCS.xml#2"}, "link": "urn:uuid:019b7212-0000-7000-8000-0000000000bb"}],
            "periods": [{"names": [{"language": "en", "text": "Winter season"}, {"language": "fr", "text": "Saison d’hiver"}], "dates": {"start_date": "2026-12-01", "end_date": "2027-02-28"}}],
        }),
        json!({
            "type": {"label": "setting"}, "text": {"language": "en", "text": "A village & its lake"},
            "places": [
                {"names": [{"language": "de", "text": "Beispieldorf", "type": {"label": "local name"}}, {"text": "Exampleton"}], "type": {"label": "Depicted"}, "code": "https://places.example/7", "coordinates": {"latitude": 45.5, "longitude": -73.25}, "note": "from the hill"},
                {"code": "https://places.example/8"},
            ],
            "periods": [{"dates": {"start_year": "1890", "end_year": "1899", "period": "the nineties"}, "link": "https://periods.example/1890"}, {"names": [{"text": "Harvest"}]}],
        }),
    ]
}

/// The "done when" of the issue.
#[test]
fn a_recording_names_its_venue_and_its_period() {
    let folder = Folder::new("coverage");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for coverage in all() {
        store.add(TAKE, "coverage", &coverage, &operator()).unwrap();
    }
    assert_eq!(values_of(&store.asset(TAKE).unwrap(), "coverage"), all());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in [
        "<ebucore:temporal><ebucore:PeriodOfTime startDate=\"2026-12-01\" endDate=\"2027-02-28\"><ebucore:periodName xml:lang=\"en\">Winter season</ebucore:periodName>",
        "locationId=\"urn:uuid:019b7212-0000-7000-8000-0000000000bb\"><ebucore:name>Studio A</ebucore:name></ebucore:location>",
        "<ebucore:coordinates><ebucore:posy>45.5</ebucore:posy><ebucore:posx>-73.25</ebucore:posx></ebucore:coordinates><ebucore:code>https://places.example/7</ebucore:code>",
    ] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "coverage"), all());
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &operator()).unwrap().0.added, 0);
}

#[test]
fn a_coverage_is_found_by_its_place_and_its_period() {
    let folder = Folder::new("coverage-search");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for coverage in all() {
        store.add(TAKE, "coverage", &coverage, &operator()).unwrap();
    }
    for (words, text) in [("studio", "Studio A"), ("saison hiver", "Saison d’hiver"), ("nineties", "the nineties"), ("lake", "A village & its lake"), ("hill", "from the hill")] {
        assert_eq!(found(&store, words), [text]);
    }
}

#[test]
fn what_a_coverage_loses_is_told() {
    let folder = Folder::new("coverage-lost");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore"><e:coreMetadata><e:coverage><e:temporal note="x"/><e:spatial>
        <e:location locationId="7"><e:name>Hall</e:name><e:coordinates><e:posy>north</e:posy><e:posx>1</e:posx></e:coordinates><e:code>urn:x:1</e:code><e:code>urn:x:2</e:code><e:altitude>12</e:altitude></e:location>
        </e:spatial></e:coverage><e:coverage/></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "coverage"), [json!({"places": [{"names": [{"text": "Hall"}], "code": "urn:x:1"}]})]);
    let told = imported.not_read.join("\n");
    for part in ["temporal: not kept: note", "locationId is not a link", "not two numbers", "a second code", "altitude", "needs a place, a period or a text"] {
        assert!(told.contains(part), "{part}\n{told}");
    }
}

#[test]
fn a_wrong_coverage_is_refused_with_its_reason() {
    let names = json!([{"text": "Hall"}]);
    for (coverage, reason) in [
        (json!({}), "needs a place, a period or a text"),
        (json!({"text": {"text": ""}}), "is empty"),
        (json!({"text": {"text": "x"}, "type": {}}), "needs a label or a link"),
        (json!({"places": [{}]}), "needs a name or a code"),
        (json!({"places": [{"names": [{"text": " "}]}]}), "is empty"),
        (json!({"places": [{"names": names, "type": {}}]}), "needs a label or a link"),
        (json!({"places": [{"names": names, "link": "hall"}]}), "is not a link"),
        (json!({"places": [{"code": "hall"}]}), "is not a link"),
        (json!({"places": [{"names": names, "coordinates": {"latitude": 91, "longitude": 0}}]}), "are degrees"),
        (json!({"places": [{"names": names, "coordinates": {"latitude": 0, "longitude": -181}}]}), "are degrees"),
        (json!({"places": [{"names": names, "coordinates": {"latitude": 0}}]}), "missing field"),
        (json!({"places": [{"names": names, "note": ""}]}), "is empty"),
        (json!({"periods": [{}]}), "needs a name or dates"),
        (json!({"periods": [{"names": [{"text": "One"}, {"text": "Two"}]}]}), "two texts"),
        (json!({"periods": [{"dates": {"start_date": "2026-12-30", "end_date": "2026-12-01"}}]}), "ends before it starts"),
        (json!({"periods": [{"names": [{"text": "One"}], "link": "one"}]}), "is not a link"),
        (json!({"venue": "Hall"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Coverage>().check)(&coverage);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{coverage}: {result:?}");
    }
}
