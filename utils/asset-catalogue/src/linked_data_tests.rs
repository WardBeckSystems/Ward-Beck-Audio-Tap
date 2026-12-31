// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the linked data (WardBeckSystems/WBSps.ca-Site-building-tools#195).

use super::*;
use crate::tests::{exchange::full_asset, main_title, operator, Folder, EXPORT, TAKE};
use roxmltree::Document;
use std::collections::BTreeSet;

const ONTOLOGY: &str = "http://www.ebu.ch/metadata/ontologies/ebucore/ebucore#";
const SYNTAX: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Checks that the ontology has each class and property in the document, when `EBUCORE_ONTOLOGY` names its file. It is not
/// in this repository. README.md says how to get it.
fn check_ontology(text: &str) {
    let Some(path) = std::env::var_os("EBUCORE_ONTOLOGY") else { return };
    let ontology = std::fs::read_to_string(path).unwrap();
    let ontology = Document::parse_with_options(&ontology, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let known: BTreeSet<&str> = ontology.descendants().filter_map(|node| node.attribute((SYNTAX, "about"))?.strip_prefix(ONTOLOGY)).collect();
    let document = Document::parse(text).unwrap();
    let unknown: BTreeSet<&str> = document.descendants().filter(|node| node.tag_name().namespace() == Some(ONTOLOGY)).map(|node| node.tag_name().name()).filter(|name| !known.contains(name)).collect();
    assert!(known.len() > 500 && unknown.is_empty(), "{unknown:?}");
}

#[test]
fn the_asset_its_file_its_rights_and_its_publications_are_linked() {
    let folder = Folder::new("linked-data");
    let store = full_asset(&folder);
    let text = store.ebucore_linked_data(TAKE).unwrap();
    check_ontology(&text);
    if let Some(copy) = std::env::var_os("EBUCORE_LINKED_DATA_COPY") {
        std::fs::write(copy, &text).unwrap();
    }
    let document = Document::parse(&text).unwrap();
    let all = |name: &str| document.descendants().filter(|node| node.has_tag_name((ONTOLOGY, name))).collect::<Vec<_>>();
    let about = |name: &str| all(name)[0].attribute((SYNTAX, "about")).unwrap().to_string();
    let points_to = |name: &str| all(name).into_iter().filter_map(|node| node.attribute((SYNTAX, "resource"))).collect::<Vec<_>>();
    assert_eq!((about("EditorialObject"), about("MediaResource")), (format!("urn:uuid:{TAKE}"), format!("urn:uuid:{TAKE}#format")));
    // The publication and the planned one point to the file, to the rights and to the content.
    assert_eq!(points_to("playsOut"), [about("MediaResource"), about("MediaResource")]);
    assert_eq!(points_to("isCoveredBy"), [about("Rights"), about("Rights")]);
    assert_eq!(points_to("publishes"), [about("EditorialObject"), about("EditorialObject")]);
    assert_eq!(points_to("hasRelatedPublicationEvent"), ["urn:example:plan:1"]);
    let text_in = |name: &str| all(name)[0].text().unwrap_or_default();
    assert_eq!((text_in("title"), text_in("sampleRate"), text_in("publicationStartDateTime"), text_in("publishedStartDateTime")), ("Nuit d’été", "48000", "2026-12-31T00:03:00Z", "2026-12-31T00:00:00Z"));
    assert_eq!((text_in("loudnessIntegratedLoudness"), text_in("loudnessMaxTruepeak"), all("loudnessRange").len()), ("-23", "-INF", 0));
    assert_eq!((text_in("ratingScaleMax"), all("AudienceRating").len()), ("5", 1));
    // What has no place in the ontology is named.
    for left_out in ["hash: hashFunction", "metadataProvider", "format: not kept: start", "alternativeTitle: not kept: typeLabel"] {
        assert!(text.contains(left_out), "{left_out}\n{text}");
    }
}

#[test]
fn what_may_not_leave_is_not_in_the_linked_data_either() {
    let folder = Folder::new("linked-data-private");
    let store = folder.store();
    store.register_asset(EXPORT).unwrap();
    store.add(EXPORT, "titles", &main_title("en", "Snow & <ice>"), &operator()).unwrap();
    let rating = serde_json::json!({"kind": "score", "values": [{"text": "4"}], "scale": {"minimum": "1", "maximum": "5"}, "provider": {"who": "person", "names": [{"text": "A. Listener"}]}});
    store.add(EXPORT, "ratings", &rating, &operator()).unwrap();
    let text = store.ebucore_linked_data(EXPORT).unwrap();
    check_ontology(&text);
    assert!(text.contains("<ec:title xml:lang=\"en\">Snow &amp; &lt;ice&gt;</ec:title>") && !text.contains("Listener") && !text.contains("<!--"), "{text}");
    assert!(matches!(store.ebucore_linked_data(TAKE), Err(Error::NotFound(_))));
}
