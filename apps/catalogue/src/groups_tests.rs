// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The route test of each EBUCore element group (EBU (European Broadcasting Union) Tech 3293;
//! WardBeckSystems/WBSps.ca-Site-building-tools#171 to #193): `/api/catalogue` shows a value of the group, changes it and
//! removes it, the document of `/api/catalogue/ebucore` has it, and a group of the technical or the rights tier is refused
//! without a privileged action. The there-and-back test of each group through a document is beside its data type, in
//! utils/asset-catalogue/src/types.

use crate::tests::{act, act_as, get, ASSET};
use serde_json::{json, Value};
use wbs_common::guard::Caller;

const ROUTE: &str = "/api/catalogue";
/// The asset of these tests. It is in the catalogue of the test program only.
const TAKE: &str = "019b7212-0000-7000-8000-0000000000e1";

/// One group: its issue, its data type, a value, the field that the test changes (a JSON (JavaScript Object Notation) pointer) with its new value, and the
/// text that the document has after the change.
struct Group {
    issue: u32,
    data_type: &'static str,
    value: Value,
    field: &'static str,
    new: Value,
    in_document: &'static str,
}

fn group(issue: u32, data_type: &'static str, value: Value, field: &'static str, new: Value, in_document: &'static str) -> Group {
    Group { issue, data_type, value, field, new, in_document }
}

/// A value of each group, in the order of the issues.
fn groups() -> Vec<Group> {
    let position = json!({"sample": 48_000, "sample_rate": 48_000, "duration_samples": 480});
    let reading = |value: f64, unit: &str| json!({"state": "measured", "value": value, "unit": unit});
    let person = json!({"who": "person", "names": [{"text": "Group Person"}], "agreed": true});
    vec![
        group(171, "titles", json!({"kind": "main", "texts": [{"language": "en", "text": "Group title"}]}), "/texts/0/text", json!("Group title two"), "Group title two"),
        group(172, "identifiers", json!({"value": "GROUP-1", "scheme": {"label": "house number"}}), "/value", json!("GROUP-2"), "GROUP-2"),
        group(173, "people", json!({"kind": "contributor", "party": {"who": "person", "names": [{"text": "Group Person"}], "roles": [{"label": "Composer"}], "agreed": true}}), "/party/roles/0/label", json!("Arranger"), "Arranger"),
        group(174, "subjects", json!({"kind": "subject", "texts": [{"language": "en", "text": "group-tag"}], "type": {"label": "tag"}}), "/texts/0/text", json!("group-tag-two"), "group-tag-two"),
        group(175, "descriptions", json!({"texts": [{"language": "en", "text": "A group synopsis"}], "type": {"label": "Synopsis"}}), "/texts/0/text", json!("A second group synopsis"), "A second group synopsis"),
        group(176, "dates", json!({"kind": "created", "dates": {"date": "2026-12-30", "time": "20:15:00-05:00"}}), "/dates/time", json!("20:16:00-05:00"), "20:16:00-05:00"),
        group(177, "types", json!({"kind": "genre", "term": {"label": "Group genre", "link": "https://terms.example/genre#1"}}), "/term/label", json!("Group genre two"), "Group genre two"),
        group(178, "formats", json!({"format_id": "urn:example:format:group", "container": {"name": "WAVE"}, "audio": {"name": "PCM", "sampling_rate": 48_000, "channels": 2}, "duration": {"units": 96_480, "rate": 48_000}}), "/audio/channels", json!(6), "<ebucore:channels>6</ebucore:channels>"),
        group(179, "audio_definition_model", json!({"programme": {"name": "Group programme", "language": "en"}, "sources": [{"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}}]}), "/programme/name", json!("Group programme two"), "Group programme two"),
        group(180, "loudness", json!({"integrated_loudness": reading(-23.0, "LUFS"), "loudness_range": reading(6.0, "LU"), "true_peak": reading(-3.0, "dBTP"), "maximum_momentary": reading(-19.5, "LUFS"), "maximum_short_term": reading(-21.0, "LUFS"), "standards": ["ITU-R BS.1770-4"]}), "/integrated_loudness/value", json!(-24.5), "-24.5"),
        group(181, "sources", json!({"language": "en", "text": "Group take 7"}), "/text", json!("Group take 8"), "Group take 8"),
        group(182, "languages", json!({"language": "fr-CA", "on": {"kind": "track", "name": "2"}}), "/language", json!("en-CA"), "en-CA"),
        group(183, "relations", json!({"relation": "isDerivedFrom", "target": {"asset": "019b7212-0000-7000-8000-0000000000e2"}}), "/target/asset", json!("019b7212-0000-7000-8000-0000000000e3"), "urn:uuid:019b7212-0000-7000-8000-0000000000e3"),
        group(184, "coverage", json!({"places": [{"names": [{"text": "Group Studio A"}]}]}), "/places/0/names/0/text", json!("Group Studio B"), "Group Studio B"),
        group(185, "rights", json!({"rights_id": "urn:example:rights:group", "holders": [{"who": "organisation", "names": [{"text": "Group Concerts"}]}], "may_leave": true}), "/holders/0/names/0/text", json!("Group Concerts Two"), "Group Concerts Two"),
        group(186, "versions", json!({"label": "Group mix 2", "language": "en", "type": {"label": "mix revision"}}), "/label", json!("Group mix 3"), "Group mix 3"),
        group(187, "publication_history", json!({"event_id": "urn:example:run:group", "date": "2026-12-31", "time": "00:03:00Z", "channel": {"name": "Group Two"}, "format_id": "urn:example:format:group", "rights_ids": ["urn:example:rights:group"]}), "/channel/name", json!("Group Three"), "Group Three"),
        group(188, "planning", json!({"event_id": "urn:example:plan:group", "date": "2026-12-31", "time": "00:00:00Z", "schedule_date": "2026-12-30", "channel": {"name": "Group Two"}}), "/time", json!("00:01:00Z"), "00:01:00Z"),
        group(189, "ratings", json!({"kind": "score", "values": [{"text": "4"}], "scale": {"minimum": "1", "maximum": "5"}, "provider": person}), "/scale/maximum", json!("7"), "<ebucore:ratingScaleMaxValue>7</ebucore:ratingScaleMaxValue>"),
        group(190, "events", json!({"kind": "event", "type": {"label": "cue"}, "names": [{"language": "en", "text": "Group cue"}], "position": position}), "/names/0/text", json!("Group cue two"), "Group cue two"),
        group(191, "parts", json!({"position": position, "name": "Group clip", "type": {"label": "virtual clip"}, "clip": "019b7212-0000-7000-8000-0000000000e4"}), "/name", json!("Group clip two"), "Group clip two"),
        group(192, "text_lines", json!({"text": "Group note", "language": "en", "position": position}), "/text", json!("Group note two"), "Group note two"),
        group(193, "equipment", json!({"kind": "microphone", "model": "Group R 1", "position": position}), "/model", json!("Group R 2"), "Group R 2"),
    ]
}

/// Sends the request as it is, and when the route refuses it for its tier, again as a privileged action. Gives the answer, and
/// whether the privileged action was needed.
fn edit(mut body: Value, needs_privilege: bool) -> (u16, Value) {
    let plain = act(body.clone());
    if !needs_privilege {
        return plain;
    }
    assert!(plain.0 == 400 && plain.1["error"].as_str().unwrap().contains(" tier"), "without a privileged action it is refused for its tier: {plain:?}");
    body["privileged"] = json!({"reason": "the test of the groups"});
    act_as(Caller::ThisComputerWithToken, ROUTE, &body)
}

/// Gives the entries of one data type. Some are made by the catalogue itself, as the identifier that is the UUID (Universally
/// Unique Identifier) of the asset.
fn entries_of(entries: &Value) -> &[Value] {
    entries.as_array().map_or(&[], Vec::as_slice)
}

fn document() -> String {
    let reply = wbs_plugin::route_get("/api/catalogue/ebucore", &format!("uuid={TAKE}")).unwrap().unwrap();
    let wbs_plugin::reply::Reply::Raw(200, _, body) = reply else { panic!("the document of the asset") };
    String::from_utf8(body).unwrap()
}

/// Checks the document against the EBUCore schema when `EBUCORE_SCHEMA` names it (it needs python3 with lxml), as the tests of
/// utils/asset-catalogue do. The schema is not in this repository.
fn check_schema(document: &str) {
    let Some(schema) = std::env::var_os("EBUCORE_SCHEMA") else { return };
    let path = wbs_log::test_folder().unwrap().join("groups-document.xml");
    std::fs::write(&path, document).unwrap();
    const CHECK: &str = "import sys; from lxml import etree; etree.XMLSchema(etree.parse(sys.argv[1])).assertValid(etree.parse(sys.argv[2]))";
    let output = std::process::Command::new("python3").args(["-I", "-c", CHECK]).arg(schema).arg(&path).output().unwrap();
    assert!(output.status.success(), "{}\n{document}", String::from_utf8_lossy(&output.stderr));
}

/// The test of the groups. tests.rs calls it, because all tests share the one database of the program.
pub fn check() {
    assert_eq!(act(json!({"action": "register", "uuid": TAKE})).0, 200);
    let tiers = get("").1["data_types"].clone();
    let needs_privilege = |data_type: &str| tiers.as_array().unwrap().iter().find(|listed| listed["name"] == data_type).is_some_and(|listed| listed["editable"] == false);
    let groups = groups();
    assert_eq!(groups.iter().map(|group| group.issue).collect::<Vec<_>>(), (171..=193).collect::<Vec<_>>(), "one row for each group");
    let mut privileged = Vec::new();
    let mut entries = Vec::new();
    for group in &groups {
        let (issue, data_type) = (group.issue, group.data_type);
        let by_privilege = needs_privilege(data_type);
        privileged.extend(by_privilege.then_some(data_type));
        // Shown: the answer of the edit, and the next reading of the asset, have the value.
        let (status, asset) = edit(json!({"action": "add", "uuid": TAKE, "data_type": data_type, "value": group.value}), by_privilege);
        assert_eq!(status, 200, "#{issue} {data_type}: {asset}");
        let shown = get(&format!("uuid={TAKE}")).1["entries"][data_type].clone();
        let shown = entries_of(&shown).iter().find(|entry| entry["value"] == group.value).unwrap_or_else(|| panic!("#{issue} {data_type} is not shown: {shown}")).clone();
        // Edited: one field changes, and the document has it.
        let mut changed = group.value.clone();
        *changed.pointer_mut(group.field).unwrap_or_else(|| panic!("#{issue} {data_type}: {}", group.field)) = group.new.clone();
        let (status, asset) = edit(json!({"action": "change", "uuid": TAKE, "entry_id": shown["entry_id"], "value": changed}), by_privilege);
        assert_eq!(status, 200, "#{issue} {data_type}: {asset}");
        let entry = entries_of(&asset["entries"][data_type]).iter().find(|entry| entry["entry_id"] == shown["entry_id"]).cloned().unwrap_or_default();
        assert_eq!(entry["value"], changed, "#{issue} {data_type}");
        assert!(document().contains(group.in_document), "#{issue} {data_type}: {} is not in\n{}", group.in_document, document());
        entries.push((group, by_privilege, entry["entry_id"].clone()));
    }
    assert_eq!(privileged, ["formats", "loudness", "rights", "publication_history"], "the groups that need a privileged action");
    // One document with every group, as the route gives it.
    check_schema(&document());
    // Removed, the last first: a publication names the format and the rights before it.
    for (group, by_privilege, entry) in entries.into_iter().rev() {
        let (status, asset) = edit(json!({"action": "remove", "uuid": TAKE, "entry_id": entry}), by_privilege);
        let is_gone = entries_of(&asset["entries"][group.data_type]).iter().all(|other| other["entry_id"] != entry);
        assert!(status == 200 && is_gone, "#{} {}: {asset}", group.issue, group.data_type);
    }
    assert_ne!(TAKE, ASSET);
    // #191 from the record of a virtual clip: its piece is a part of the recording, and the document has it.
    let clip = json!({"schema": "wbs-virtual-clip/1", "uuid": "019b7212-0000-7000-8000-0000000000e5", "name": "Group cue", "sample_rate": 48_000, "pieces": [
        {"source": {"kind": "asset", "uuid": TAKE, "sample_rate": 48_000}, "first_sample": 96_000, "last_sample": 143_999, "tracks": [1]},
    ]});
    let (status, answer) = act(json!({"action": "clip_parts", "clip": clip}));
    assert!(status == 200 && answer["parts"][0]["known"] == false && answer["not_kept"] == json!([]), "{status} {answer}");
    let text = document();
    assert!(text.contains("partName=\"Group cue\"") && text.contains("urn:uuid:019b7212-0000-7000-8000-0000000000e5") && text.contains(">48000</ebucore:editUnitNumber></ebucore:partDuration>"), "{text}");
    assert_eq!(act(json!({"action": "clip_parts", "clip": {"schema": "wbs-virtual-clip/1"}})).0, 400);
}
