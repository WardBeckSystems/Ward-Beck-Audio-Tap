// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the linked data (WardBeckSystems/WBSps.ca-Site-building-tools#195).

use super::*;
use crate::tests::{exchange::full_asset, main_title, operator, Folder, EXPORT, TAKE};
use roxmltree::{Document, Node};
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

/// One asset with a value of every data type (tests/every_type.rs).
fn asset_with_every_type(folder: &Folder) -> Store {
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    // No hold: it would close the asset to every other value. It is in no document.
    for (data_type, value) in crate::tests::every_type::values().into_iter().filter(|(data_type, _)| *data_type != "holds") {
        let edit = if data_type == "lifecycle" { crate::Edit::by_system(crate::Source::of("operator")) } else { crate::tests::privileged("operator") };
        store.add(TAKE, data_type, &value, &edit).unwrap_or_else(|error| panic!("{data_type}: {error}"));
    }
    // What the values of every_type.rs do not have, and the ontology has a property for: the language of the whole recording, and
    // a relation from one asset to another.
    store.add(TAKE, "languages", &serde_json::json!({"language": "en", "on": {"kind": "recording"}}), &operator()).unwrap();
    store.add(TAKE, "relations", &serde_json::json!({"relation": "isRelatedTo", "target": {"asset": EXPORT}}), &operator()).unwrap();
    store.add(TAKE, "relations", &serde_json::json!({"relation": "isNextInSequence", "target": {"text": "the second night"}}), &operator()).unwrap();
    store
}

/// "Document what the ontology cannot express" (WardBeckSystems/WBSps.ca-Site-building-tools#195): every data type is in the
/// linked data, or the closing comment names it. A new data type that is in neither list fails here.
#[test]
fn every_data_type_is_linked_or_named_as_left_out() {
    use super::groups::{EXPORTED, NOT_EXPORTED};
    let listed: BTreeSet<&str> = EXPORTED.iter().chain(NOT_EXPORTED).map(|(data_type, _)| *data_type).collect();
    let known: BTreeSet<&str> = crate::types::DATA_TYPES.iter().map(|data_type| data_type.name).collect();
    assert_eq!(listed, known, "each data type is in EXPORTED or in NOT_EXPORTED of linked_data_groups.rs");
    assert_eq!(EXPORTED.len() + NOT_EXPORTED.len(), known.len(), "no data type is in both");

    let folder = Folder::new("linked-data-every-type");
    let store = asset_with_every_type(&folder);
    let text = store.ebucore_linked_data(TAKE).unwrap();
    check_ontology(&text);
    let document = Document::parse(&text).unwrap();
    let names: BTreeSet<&str> = document.descendants().filter(Node::is_element).map(|node| node.tag_name().name()).collect();
    for (data_type, name) in EXPORTED {
        assert!(names.contains(name), "{data_type}: {name} is not in\n{text}");
    }
    let comment = text.rsplit_once("<!-- In the EBUCore document and not here: ").expect("the closing comment").1;
    for (data_type, name) in NOT_EXPORTED {
        let in_document = crate::types::DATA_TYPES.iter().find(|known| known.name == *data_type).is_some_and(|known| !known.elements.is_empty());
        assert_eq!(in_document, !name.is_empty(), "{data_type}");
        assert!(comment.split("; ").any(|told| told == *name || told.starts_with(&format!("{name}:"))) || name.is_empty(), "{data_type}: {name} is not named in\n{comment}");
    }
    // What the ontology has only between two files, and what it has not at all, is named too.
    for told in ["isDerivedFrom: the ontology has it between two files, or not", "action", "language: of one track or bus", "isNextInSequence: to an identifier or a text"] {
        assert!(comment.contains(told), "{told}\n{comment}");
    }
    let related = document.descendants().find(|node| node.has_tag_name((ONTOLOGY, "hasRelatedAsset"))).and_then(|node| node.attribute((SYNTAX, "resource")));
    assert_eq!(related, Some(format!("urn:uuid:{EXPORT}").as_str()));
    // Who did not agree to be named is not in the document, and so not here.
    assert!(text.contains("Named") && !text.contains("Hidden"), "{text}");
    // The parts keep their place in samples, with the edit unit of one sample.
    let part = document.descendants().find(|node| node.has_tag_name((ONTOLOGY, "Part")) && node.children().any(|child| child.has_tag_name((ONTOLOGY, "durationEditUnits")))).unwrap();
    let of_part = |name: &str| part.children().find(|child| child.has_tag_name((ONTOLOGY, name))).and_then(|child| child.text()).unwrap_or_default().to_string();
    assert_eq!((of_part("startEditUnits"), of_part("durationEditUnits"), of_part("title")), ("96000".to_string(), "480".to_string(), "First half".to_string()));
    assert!((of_part("editUnit").parse::<f64>().unwrap() - 1.0 / 48_000.0).abs() < 1e-12);
}
