// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the ratings (WardBeckSystems/WBSps.ca-Site-building-tools#189).

use super::*;
use crate::tests::{check_schema, found, operator, Folder, EXPORT, TAKE};
use crate::Error;
use serde_json::{json, Value};

/// A score and an audience rating, with every field.
fn both() -> [Value; 2] {
    [
        json!({
            "kind": "score", "values": [{"text": "4.5"}], "link": "https://example.org/reviews/7", "scale": {"minimum": "1", "maximum": "5"},
            "provider": {"who": "organisation", "names": [{"text": "Example Review"}], "link": "https://example.org/reviews"}, "type": {"label": "quality of the recording"}, "format": {"label": "stars"}, "reason": "clear & quiet",
        }),
        json!({
            "kind": "audience", "values": [{"language": "en", "text": "14A"}, {"language": "fr-CA", "text": "14A (avec un adulte)"}], "provider": {"who": "organisation", "names": [{"text": "Example Board"}]},
            "system": "Example Film System", "environment": "broadcast", "logo": "https://example.org/14a.png", "not_rated": false, "adult_content": false,
            "regions": [{"label": "Canada"}], "exclusion_regions": [{"label": "France"}],
        }),
    ]
}

fn values(asset: &Value) -> Vec<Value> {
    asset["entries"]["ratings"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue.
#[test]
fn a_rating_exports_with_its_scale_and_its_author_and_the_two_kinds_stay_apart() {
    let folder = Folder::new("ratings");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for rating in both() {
        store.add(TAKE, "ratings", &rating, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let [score, audience] = ["rating", "audienceRating"].map(|name| {
        let (start, end) = (document.find(&format!("<ebucore:{name} ")).unwrap(), document.find(&format!("</ebucore:{name}>")).unwrap());
        &document[start..end]
    });
    for part in [">4.5</ebucore:ratingValue>", "<ebucore:ratingScaleMaxValue>5</ebucore:ratingScaleMaxValue><ebucore:ratingScaleMinValue>1</ebucore:ratingScaleMinValue>", "<ebucore:organisationName>Example Review</ebucore:organisationName>"] {
        assert!(score.contains(part), "{part}\n{score}");
    }
    assert!(audience.contains("ratingSystem=\"Example Film System\"") && !audience.contains("Scale"), "{audience}");
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values(&asset), both());
    assert!(!imported.not_read.iter().any(|reason| reason.contains("ating")), "{imported:?}");
    assert_eq!(found(&store, "example review").len(), 2);
}

#[test]
fn the_name_of_a_person_who_rated_stays_until_it_is_declared() {
    let folder = Folder::new("ratings-person");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let mut rating = both()[0].clone();
    rating["provider"] = json!({"who": "person", "names": [{"text": "A. Listener"}]});
    let asset = store.add(TAKE, "ratings", &rating, &operator()).unwrap();
    assert!(!store.ebucore(TAKE).unwrap().contains("Listener"));
    rating["provider"]["agreed"] = json!(true);
    store.change(TAKE, asset["entries"]["ratings"][0]["entry_id"].as_i64().unwrap(), &rating, &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(document.contains("<ebucore:contactDetails><ebucore:name>A. Listener</ebucore:name>"), "{document}");
}

#[test]
fn a_wrong_rating_is_refused_and_what_a_document_has_more_is_told() {
    let with = |rating: usize, name: &str, value: Value| {
        let mut rating = both()[rating].clone();
        if value.is_null() { rating.as_object_mut().unwrap().remove(name) } else { rating.as_object_mut().unwrap().insert(name.into(), value) };
        rating
    };
    for (rating, reason) in [
        (with(0, "scale", json!(null)), "needs its scale"),
        (with(0, "provider", json!(null)), "who gave it"),
        (with(0, "values", json!([{"text": "6"}])), "6 is not on the scale from 1 to 5"),
        (with(0, "scale", json!({"minimum": "5", "maximum": "1"})), "under its maximum"),
        (with(0, "scale", json!({"minimum": "1"})), "missing field"),
        (with(0, "not_rated", json!(true)), "has no value"),
        (with(1, "scale", json!({"minimum": "1", "maximum": "5"})), "is not a score"),
        (with(1, "system", json!(null)), "needs its system"),
        (with(1, "values", json!(null)), "needs a value or a link"),
        (with(1, "kind", json!("both")), "unknown variant"),
        (with(1, "logo", json!("a picture")), "is not a link"),
    ] {
        let result = (crate::DataType::of::<Rating>().check)(&rating);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{reason}: {result:?}");
    }
    let check = crate::DataType::of::<Rating>().check;
    assert!(check(&json!({"kind": "score", "values": [{"text": "like"}], "scale": {"minimum": "not like", "maximum": "like"}, "provider": {"who": "organisation", "names": [{"text": "A"}]}})).is_ok());
    assert!(check(&json!({"kind": "audience", "not_rated": true, "system": "Example Film System"})).is_ok());
    let folder = Folder::new("ratings-more");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata><rating><ratingValue>4</ratingValue></rating>
        <audienceRating ratingSystem="One"><ratingValue>PG</ratingValue><ratingLink>https://example.org/a</ratingLink><ratingLink>https://example.org/b</ratingLink><ratingRegion><country typeLabel="Canada"/><countryRegion typeLabel="Quebec"/></ratingRegion></audienceRating></coreMetadata></ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values(&asset), [json!({"kind": "audience", "values": [{"text": "PG"}], "link": "https://example.org/a", "system": "One", "regions": [{"label": "Canada"}]})]);
    for told in ["ratings: a score needs its scale (minimum and maximum)", "rating: ratingLink, more than one text without a language", "rating: ratingRegion: not kept: countryRegion"] {
        assert!(imported.not_read.contains(&told.to_string()), "{told}: {imported:?}");
    }
}
