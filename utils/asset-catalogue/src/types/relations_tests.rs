// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the relations and the lineage graph (WardBeckSystems/WBSps.ca-Site-building-tools#183).

use super::*;
use crate::tests::{check_schema, found, operator, write_wave, Folder, EXPORT, TAKE};
use crate::Store;
use serde_json::{json, Value};

const SECOND_TAKE: &str = "019b7212-0000-7000-8000-000000000011";
const STEM: &str = "019b7212-0000-7000-8000-000000000012";
const SECOND_STEM: &str = "019b7212-0000-7000-8000-000000000013";
const MIX: &str = "019b7212-0000-7000-8000-000000000014";

fn relation(name: &str, target: &str) -> Value {
    json!({"relation": name, "target": {"asset": target}})
}

fn relate(store: &Store, asset: &str, name: &str, target: &str) -> Result<Value> {
    store.add(asset, "relations", &relation(name, target), &operator())
}

fn relations(asset: &Value) -> Vec<Value> {
    asset["entries"]["relations"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// Gives the UUIDs (Universally Unique Identifier) in one list of the lineage, in the order of their text.
fn uuids<'answer>(answer: &'answer Value, list: &str) -> Vec<&'answer str> {
    let mut uuids: Vec<&str> = answer[list].as_array().unwrap().iter().map(|step| step["uuid"].as_str().unwrap()).collect();
    uuids.sort_unstable();
    uuids
}

/// Two takes, an edit of the first one (an export file), a stem of each, and a mix of both stems.
fn session(folder: &Folder) -> Store {
    let store = folder.store();
    let (take, edit) = (folder.0.join("take.wav"), folder.0.join("edit.wav"));
    write_wave(&take, TAKE, None, &[1; 6], &[]);
    write_wave(&edit, EXPORT, Some("export"), &[2; 6], &[]);
    store.register_file(&edit).unwrap();
    store.register_file(&take).unwrap();
    for uuid in [SECOND_TAKE, STEM, SECOND_STEM, MIX] {
        store.register_asset(uuid).unwrap();
    }
    relate(&store, STEM, "isDerivedFrom", EXPORT).unwrap();
    relate(&store, SECOND_STEM, "isDerivedFrom", SECOND_TAKE).unwrap();
    relate(&store, MIX, "isDerivedFrom", STEM).unwrap();
    relate(&store, MIX, "isDerivedFrom", SECOND_STEM).unwrap();
    store
}

/// The "done when" of the issue. The edges are read from the exported documents alone.
#[test]
fn a_raw_take_an_edit_a_stem_and_a_mix_export_as_a_connected_set() {
    let folder = Folder::new("relations");
    let store = session(&folder);
    let all = [TAKE, EXPORT, SECOND_TAKE, STEM, SECOND_STEM, MIX];
    let mut edges = Vec::new();
    for uuid in all {
        let text = store.ebucore(uuid).unwrap();
        check_schema(&folder, &text);
        let document = roxmltree::Document::parse(&text).unwrap();
        for node in document.descendants().filter(|node| node.tag_name().name() == "isDerivedFrom") {
            let Some(Target::Asset(target)) = read_target(node, &mut Vec::new()) else { panic!("{text}") };
            edges.push((uuid, target.as_str().to_string()));
        }
    }
    let expected = [(EXPORT, TAKE), (STEM, EXPORT), (SECOND_STEM, SECOND_TAKE), (MIX, STEM), (MIX, SECOND_STEM)];
    assert_eq!(edges, expected.map(|(asset, target)| (asset, target.to_string())), "each edge is there once");
    let mut connected = vec![MIX];
    while let Some((asset, target)) = edges.iter().find(|(asset, target)| connected.contains(asset) != connected.contains(&target.as_str())) {
        let new = if connected.contains(asset) { target.as_str() } else { asset };
        connected.push(all.into_iter().find(|uuid| *uuid == new).unwrap());
    }
    assert_eq!(connected.len(), all.len());
    // Another catalogue that gets the documents has the same graph.
    let other_folder = Folder::new("relations-other");
    let other = other_folder.store();
    for uuid in all {
        other.register_asset(uuid).unwrap();
        other.import_ebucore(uuid, &store.ebucore(uuid).unwrap(), &operator()).unwrap();
    }
    assert_eq!(uuids(&other.lineage(MIX).unwrap(), "ancestors"), uuids(&store.lineage(MIX).unwrap(), "ancestors"));
}

#[test]
fn an_edge_is_kept_once_and_read_from_both_ends() {
    let folder = Folder::new("relations-ends");
    let store = session(&folder);
    let take = store.lineage(TAKE).unwrap();
    assert_eq!((uuids(&take, "ancestors"), uuids(&take, "descendants")), (vec![], vec![EXPORT, STEM, MIX]));
    assert_eq!(take["descendants"][2], json!({"uuid": MIX, "steps": 3, "in_catalogue": true}));
    let mix = store.lineage(MIX).unwrap();
    assert_eq!((uuids(&mix, "ancestors"), uuids(&mix, "descendants")), (vec![TAKE, EXPORT, SECOND_TAKE, STEM, SECOND_STEM], vec![]));
    // One row, seen from its two ends.
    let from_edit = store.lineage(EXPORT).unwrap()["relations"][0].clone();
    assert_eq!(take["relations"], json!([{"entry_id": from_edit["entry_id"], "relation": "isDerivedFrom", "asset": EXPORT, "target": TAKE, "side": "below"}]));
    assert_eq!(from_edit["side"], "above");
    assert!(relations(&store.asset(TAKE).unwrap()).is_empty());
    assert_eq!(mix["complete"], true);
}

#[test]
fn the_same_edge_from_the_other_end_is_refused() {
    let folder = Folder::new("relations-twice");
    let store = session(&folder);
    relate(&store, MIX, "isVersionOf", TAKE).unwrap();
    relate(&store, MIX, "hasParent", SECOND_TAKE).unwrap();
    relate(&store, STEM, "isRelatedTo", SECOND_STEM).unwrap();
    for (asset, name, target) in [(TAKE, "hasVersion", MIX), (SECOND_TAKE, "hasChild", MIX), (SECOND_TAKE, "isParentOf", MIX), (MIX, "isChildOf", SECOND_TAKE), (SECOND_STEM, "isRelatedTo", STEM)] {
        assert!(matches!(relate(&store, asset, name, target), Err(Error::Refused(reason)) if reason.contains("already")), "{name}");
    }
    // The same relation with a note is the same edge: the first one is changed.
    let with_note = json!({"relation": "isVersionOf", "target": {"asset": TAKE}, "note": "louder"});
    assert!(store.add(MIX, "relations", &with_note, &operator()).is_err());
    let entry = store.asset(MIX).unwrap()["entries"]["relations"].as_array().unwrap().iter().find(|entry| entry["value"]["relation"] == "isVersionOf").unwrap()["entry_id"].as_i64().unwrap();
    assert!(relations(&store.change(MIX, entry, &with_note, &operator()).unwrap()).contains(&with_note));
    // Two relations of one's own kind can both be true.
    for label in ["recorded beside", "same room as"] {
        store.add(TAKE, "relations", &json!({"relation": "relation", "target": {"asset": SECOND_TAKE}, "type": {"label": label}}), &operator()).unwrap();
    }
}

#[test]
fn a_loop_is_refused_only_where_the_relation_cannot_loop() {
    let folder = Folder::new("relations-loop");
    let store = session(&folder);
    let before = store.asset(TAKE).unwrap();
    // Over three edges, by another name of the same family, and from either end.
    for (asset, name, target) in [(TAKE, "isDerivedFrom", MIX), (TAKE, "isVersionOf", MIX), (TAKE, "hasMaster", STEM), (MIX, "isMasterOf", TAKE), (MIX, "hasVersion", SECOND_TAKE)] {
        assert!(matches!(relate(&store, asset, name, target), Err(Error::Refused(reason)) if reason.contains("loop")), "{asset} {name}");
    }
    assert!(matches!(relate(&store, TAKE, "isRelatedTo", TAKE), Err(Error::Refused(reason)) if reason.contains("itself")));
    assert_eq!(store.asset(TAKE).unwrap(), before, "a refused edge leaves nothing");
    // A stem is a part of the mix that was made from it.
    relate(&store, STEM, "isPartOf", MIX).unwrap();
    assert!(relate(&store, MIX, "isMemberOf", STEM).is_err());
    relate(&store, TAKE, "references", MIX).unwrap();
    relate(&store, MIX, "references", TAKE).unwrap();
    relate(&store, TAKE, "requires", MIX).unwrap();
    relate(&store, MIX, "requires", TAKE).unwrap();
    // An edit that would close a loop leaves the old edge.
    let entry = store.asset(EXPORT).unwrap()["entries"]["relations"][0]["entry_id"].as_i64().unwrap();
    assert!(store.change(EXPORT, entry, &relation("isDerivedFrom", MIX), &operator()).is_err());
    assert_eq!(relations(&store.asset(EXPORT).unwrap()), [relation("isDerivedFrom", TAKE)]);
}

#[test]
fn an_export_is_registered_with_its_source_once() {
    let folder = Folder::new("relations-register");
    let store = folder.store();
    let edit = folder.0.join("edit.wav");
    write_wave(&edit, EXPORT, Some("export"), &[2; 6], &[]);
    let asset = store.register_file(&edit).unwrap();
    assert_eq!((relations(&asset), &asset["entries"]["relations"][0]["source"]), (vec![relation("isDerivedFrom", TAKE)], &json!({"kind": "file"})));
    // The take was never registered, and what was made from it is found all the same.
    let lost = store.lineage(TAKE).unwrap();
    assert_eq!(uuids(&lost, "descendants"), [EXPORT]);
    assert_eq!(store.lineage(EXPORT).unwrap()["ancestors"][0]["in_catalogue"], false);
    assert!(matches!(store.lineage(MIX), Err(Error::NotFound(_))));
    store.remove(EXPORT, asset["entries"]["relations"][0]["entry_id"].as_i64().unwrap(), &operator()).unwrap();
    assert!(relations(&store.register_file(&edit).unwrap()).is_empty(), "a person removed it");
}

#[test]
fn a_file_with_an_impossible_source_is_registered_and_told() {
    let folder = Folder::new("relations-impossible");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    relate(&store, TAKE, "isDerivedFrom", EXPORT).unwrap();
    let edit = folder.0.join("edit.wav");
    write_wave(&edit, EXPORT, Some("export"), &[2; 6], &[]);
    let asset = store.register_file(&edit).unwrap();
    assert_eq!(asset["derived_from"], TAKE);
    assert!(relations(&asset).is_empty() && asset["not_kept"][0].as_str().unwrap().contains("loop"), "{asset}");
}

/// Each name, each form of a target, and every field.
#[test]
fn every_relation_goes_through_a_document() {
    let folder = Folder::new("relations-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    let mut all: Vec<Value> = NAMES.iter().map(|name| json!({"relation": name, "target": {"text": format!("a & b {name}")}})).collect();
    all.push(json!({"relation": "isMemberOf", "target": {"identifier": {"value": "ALBUM-7", "scheme": {"label": "house number"}}}, "running_order_number": 3, "total_number_of_group_members": 12, "ordered_group": true, "note": "side A"}));
    all.push(json!({"relation": "references", "target": {"link": "https://ward-beck.ca/a?b=1&c=2"}}));
    all.push(json!({"relation": "relation", "target": {"asset": MIX}, "type": {"label": "recorded beside", "link": "https://ward-beck.ca/beside"}}));
    for value in &all {
        store.add(TAKE, "relations", value, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (_, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    // A document has the relations in the order in which they were entered.
    assert_eq!(relations(&asset), all);
    assert_eq!(store.import_ebucore(TAKE, &document, &operator()).unwrap().0.added, 0);
    assert_eq!((found(&store, "album-7").len(), found(&store, "beside").len(), found(&store, MIX).len()), (2, 2, 2));
}

#[test]
fn what_a_document_has_more_is_told_and_a_uuid_is_known_in_each_form() {
    let folder = Folder::new("relations-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = format!(
        r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:isDerivedFrom><e:relationLink>URN:UUID:{}</e:relationLink><e:relationSource/></e:isDerivedFrom>
        <e:isPartOf orderedGroupFlag="1"><dc:relation>urn:uuid:{MIX}</dc:relation></e:isPartOf>
        <e:hasPart/><e:hasVersion runningOrderNumber="two"><dc:relation>B</dc:relation></e:hasVersion>
        <e:sameAs><dc:relation>urn:uuid:{TAKE}</dc:relation></e:sameAs>
        <e:hasTrackPart><dc:relation>C</dc:relation></e:hasTrackPart></e:coreMetadata></e:ebuCoreMain>"#,
        STEM.to_uppercase()
    );
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!(relations(&asset), [relation("isDerivedFrom", STEM), json!({"relation": "isPartOf", "target": {"asset": MIX}, "ordered_group": true})]);
    for reason in ["hasTrackPart: not in this catalogue yet", "relationSource is not kept", "hasPart has no target", "runningOrderNumber \"two\"", "relation to itself"] {
        assert_eq!(imported.not_read.iter().filter(|told| told.contains(reason)).count(), 1, "{reason}: {imported:?}");
    }
}

#[test]
fn a_wrong_relation_is_refused_with_its_reason() {
    for (value, reason) in [
        (json!({"relation": "isCousinOf", "target": {"asset": MIX}}), "relation is one of"),
        (json!({"relation": "references", "target": {"asset": "MIX"}}), "is the UUID"),
        (json!({"relation": "references", "target": {"text": ""}}), "is empty"),
        (json!({"relation": "references", "target": {"link": "here"}}), "is not a link"),
        (json!({"relation": "references", "target": {"identifier": {"value": "7", "scheme": {}}}}), "needs a label or a link"),
        (json!({"relation": "references"}), "missing field"),
        (json!({"relation": "isMemberOf", "target": {"asset": MIX}, "total_number_of_group_members": 0}), "1 member or more"),
        (json!({"relation": "references", "target": {"asset": MIX}, "type": {"definition": "x"}}), "needs a label or a link"),
        (json!({"relation": "references", "target": {"asset": MIX}, "note": " "}), "is empty"),
    ] {
        let result = (crate::DataType::of::<Relation>().check)(&value);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{value}: {result:?}");
    }
}
