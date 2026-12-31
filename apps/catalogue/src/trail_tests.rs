// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of what the catalogue writes into the asset ledger. The routes have one database, so lib.rs calls the first one from
//! its test.

use super::*;
use crate::tests::{act, act_as, get, get_at};
use wbs_plugin::rewindle::{as_client, Who};

const TAKE: &str = "019b7212-0000-7000-8000-000000000061";
const EXPORT: &str = "019b7212-0000-7000-8000-000000000062";
const REPAIRED: &str = "019b7212-0000-7000-8000-000000000063";
const OPEN: &str = "019b7212-0000-7000-8000-000000000064";
const NO_FILE: &str = "019b7212-0000-7000-8000-000000000065";
const ROUTE: &str = "/api/catalogue";

/// Writes a WAVE file as SPROCKETS does: with its UUID (Universally Unique Identifier), with the checksum of its audio when it is finished, and with its source and
/// what made it when it was made from another recording.
fn write_take(path: &Path, uuid: &str, checksum: Option<&str>, made: Option<(&str, &str)>) {
    let history = made.map_or(String::new(), |(source, _)| format!("<HISTORY><PARENT_UID>{source}</PARENT_UID></HISTORY>"));
    let recipe = made.map_or(String::new(), |(_, make)| format!("<RECIPE>{}</RECIPE>", json!({"make": make})));
    let checksum = checksum.map_or(String::new(), |checksum| format!("<AUDIO_SHA256>{checksum}</AUDIO_SHA256>"));
    let ixml = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID>{history}<WARD_BECK>{recipe}{checksum}</WARD_BECK></BWFXML>");
    let ixml = format!("{ixml}{}", " ".repeat(ixml.len() % 2));
    std::fs::write(path, [&b"RIFF"[..], &(ixml.len() as u32 + 20).to_le_bytes(), b"WAVEiXML", &(ixml.len() as u32).to_le_bytes(), ixml.as_bytes(), b"data\0\0\0\0"].concat()).unwrap();
}

/// Gives the entries of an asset, the oldest first: the event, with its code when it has one.
fn entries(asset: &str) -> Vec<String> {
    let lines = ledger().history(Uuid::parse_str(asset).unwrap(), None, 1000).unwrap().lines;
    lines.iter().rev().map(|line| [line.entry["event"].as_str(), line.entry["code"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(" ")).collect()
}

/// Gives the newest entry of an asset.
fn newest(asset: &str) -> Value {
    ledger().history(Uuid::parse_str(asset).unwrap(), None, 1).unwrap().lines[0].entry.clone()
}

/// Checks the registrations: what is new is one entry, and what the catalogue had already is none.
fn a_registration_is_written_once(folder: &Path) {
    let (take, copy, export, repaired, open) = (folder.join("take.wav"), folder.join("take copy.wav"), folder.join("take export.wav"), folder.join("take repaired.wav"), folder.join("open.wav"));
    let (first, second) = ("a".repeat(64), "b".repeat(64));
    write_take(&take, TAKE, Some(&first), None);
    // SPROCKETS tells the catalogue, inside the Tap.
    let register = |path: &Path| act(json!({"action": "register", "path": path}));
    let from_sprockets = |path: &Path| as_client(Who::named("sprockets"), || register(path));
    let (status, answer) = from_sprockets(&take);
    assert_eq!((status, &answer["uuid"], answer.get("ledger_error")), (200, &json!(TAKE), None), "{answer}");
    assert_eq!(newest(TAKE), json!({"event": "sealed", "asset": TAKE, "actor": {"kind": "program", "program": "sprockets"}, "audio_sha256": first, "place": place_of(&take)}));
    from_sprockets(&take);
    assert_eq!(entries(TAKE), ["sealed"], "the same file again is nothing new");
    // A person at a page registers a copy of it at another place.
    std::fs::copy(&take, &copy).unwrap();
    assert_eq!(act_as(Caller::ThisComputer, ROUTE, &json!({"action": "register", "path": copy})).0, 200);
    assert_eq!(newest(TAKE), json!({"event": "copied", "asset": TAKE, "actor": {"kind": "person", "program": "catalogue"}, "audio_sha256": first, "place": place_of(&copy), "code": "place-registered"}));
    // What was made from it names it.
    write_take(&export, EXPORT, Some(&second), Some((TAKE, "export")));
    write_take(&repaired, REPAIRED, Some(&first), Some((TAKE, "repair")));
    assert_eq!((from_sprockets(&export).0, from_sprockets(&repaired).0), (200, 200));
    assert_eq!(newest(EXPORT), json!({"event": "exported", "asset": EXPORT, "actor": {"kind": "program", "program": "sprockets"}, "audio_sha256": second, "place": place_of(&export), "related": TAKE}));
    assert_eq!((&newest(REPAIRED)["event"], &newest(REPAIRED)["code"], &newest(REPAIRED)["related"]), (&json!("copied"), &json!("repair"), &json!(TAKE)));
    // A take that is still written, and then is closed. A client with a name that is no word of the ledger is `tap`.
    write_take(&open, OPEN, None, None);
    assert_eq!(as_client(Who::named("xtm:studio-a#3f2c"), || register(&open)).0, 200);
    assert_eq!(newest(OPEN)["actor"], json!({"kind": "program", "program": "tap"}));
    write_take(&open, OPEN, Some(&second), None);
    register(&open);
    register(&open);
    assert_eq!(entries(OPEN), ["made", "sealed"]);
    assert_eq!((act(json!({"action": "register", "uuid": NO_FILE})).0, act(json!({"action": "register", "uuid": NO_FILE})).0), (200, 200));
    assert_eq!(entries(NO_FILE), ["made without-file"]);
}

/// Checks the edits, the documents that are given out, and the export of the whole catalogue.
fn a_change_and_a_read_are_written() {
    let title = json!({"kind": "main", "texts": [{"text": "Ledger"}]});
    let (_, asset) = act(json!({"action": "add", "uuid": EXPORT, "data_type": "titles", "value": title}));
    let entry = asset["entries"]["titles"][0]["entry_id"].clone();
    assert_eq!(asset.get("ledger_error"), None);
    let other = json!({"kind": "main", "texts": [{"text": "Ledger, again"}]});
    assert_eq!(act(json!({"action": "change", "uuid": EXPORT, "entry_id": entry, "value": other})).0, 200);
    let document = String::from_utf8(match wbs_plugin::route_get("/api/catalogue/ebucore", &format!("uuid={EXPORT}")).unwrap().unwrap() {
        wbs_plugin::reply::Reply::Raw(200, _, body) => body,
        _ => panic!("no document"),
    }).unwrap();
    get_at("/api/catalogue", &format!("uuid={EXPORT}"));
    assert_eq!(act(json!({"action": "remove", "uuid": EXPORT, "entry_id": entry})).0, 200);
    assert_eq!(act(json!({"action": "import", "uuid": EXPORT, "xml": document})).0, 200);
    // A refused edit is no entry.
    assert_eq!(act(json!({"action": "add", "uuid": EXPORT, "data_type": "rights", "value": {}})).0, 400);
    for _ in 0..3 {
        assert!(wbs_plugin::route_get("/api/catalogue/ebucore", &format!("uuid={EXPORT}&form=rdf")).unwrap().is_ok());
    }
    assert_eq!(act(json!({"action": "archive", "uuid": EXPORT})).0, 200);
    assert_eq!(entries(EXPORT), ["exported", "changed added-titles", "changed changed-value", "accessed ebucore-document", "changed removed-value", "changed imported-ebucore", "accessed ebucore-linked-data", "changed archived"]);
    assert!(!format!("{:?}", ledger().history(Uuid::parse_str(EXPORT).unwrap(), None, 100).unwrap().lines).contains("Ledger"), "no value is in the ledger");
    // The records of the whole catalogue are for a caller whose role has every tier, with a reason.
    let export = |caller: Caller, query: &str| wbs_plugin::caller::as_caller(ROUTE, caller, || get(query));
    assert!(export(Caller::ThisComputerWithToken, "export=0").1["error"].as_str().unwrap().contains("reason says why"));
    assert!(export(Caller::ThisComputer, "export=0&reason=a+move").1["error"].as_str().unwrap().contains("not for this-computer"));
    let (status, document) = export(Caller::ThisComputerWithToken, "export=0&reason=a+move+to+another+computer&limit=1000");
    assert_eq!((status, &document["schema"], &document["next"]), (200, &json!("wbs-asset-catalogue/1"), &Value::Null), "{document}");
    assert!(document["assets"].as_array().unwrap().iter().any(|asset| asset["uuid"] == EXPORT));
    assert_eq!(newest(EXPORT), json!({"event": "accessed", "asset": EXPORT, "actor": {"kind": "person", "program": "catalogue"}, "code": "catalogue-export"}));
    // The same document into this catalogue: everything is there already, and nothing is written.
    let import = |caller: Caller, body: &Value| act_as(caller, ROUTE, body);
    let body = json!({"action": "import_catalogue", "document": document, "privileged": {"reason": "a test"}});
    assert!(import(Caller::ThisComputer, &body).1["error"].as_str().unwrap().contains("not for this-computer"));
    let (status, done) = import(Caller::ThisComputerWithToken, &body);
    assert_eq!((status, &done["assets"], done["already_there"].as_array().unwrap().len()), (200, &json!(0), document["assets"].as_array().unwrap().len()), "{done}");
    // An asset that this catalogue does not have comes in, with its values, and is in the ledger.
    const FOREIGN: &str = "019b7212-0000-7000-8000-000000000066";
    let foreign = json!({"uuid": FOREIGN, "role": "archived", "registered_at": "2026-12-31T00:00:00.000Z", "changed_at": "2026-12-31T00:00:00.000Z", "entries": {"titles": [{"value": title, "source": {"kind": "import"}}]}});
    let (status, done) = import(Caller::ThisComputerWithToken, &json!({"action": "import_catalogue", "document": {"schema": "wbs-asset-catalogue/1", "assets": [foreign]}, "privileged": {"reason": "a test"}}));
    assert_eq!((status, &done["added"], &done["entries"], done.get("ledger_error")), (200, &json!([FOREIGN]), &json!(1), None), "{done}");
    assert_eq!((entries(FOREIGN), get(&format!("uuid={FOREIGN}")).1["entries"]["titles"][0]["value"].clone()), (vec!["made catalogue-import".to_string()], title));
}

/// Checks that a person can say that a recording is deleted, and only then, and that the scrubber is told by the ledger.
fn a_deletion_is_declared_by_a_person(folder: &Path) {
    let asset = Uuid::parse_str(OPEN).unwrap();
    let declare = || act_as(Caller::ThisComputer, ROUTE, &json!({"action": "deleted", "uuid": OPEN}));
    assert!(declare().1["error"].as_str().unwrap().contains("only a purge candidate"));
    assert_eq!(act(json!({"action": "state", "uuid": OPEN, "state": "purge_candidate", "by": "A. Person", "why": "a false start"})).0, 200);
    let (status, answer) = declare();
    assert!(status == 409 && answer["error"].as_str().unwrap().contains("still there"), "{answer}");
    assert!(!ledger().is_deleted(asset).unwrap());
    std::fs::remove_file(folder.join("open.wav")).unwrap();
    let (status, answer) = declare();
    assert_eq!((status, &answer["deleted"]), (200, &json!(true)), "{answer}");
    assert!(ledger().is_deleted(asset).unwrap());
    assert_eq!(newest(OPEN), json!({"event": "deleted", "asset": OPEN, "actor": {"kind": "person", "program": "catalogue"}, "code": "declared-by-a-person"}));
    assert_eq!(get(&format!("uuid={OPEN}")).0, 200, "the record stays");
    assert_eq!(act(json!({"action": "deleted", "uuid": "019b7212-0000-7000-8000-00000000006f"})).0, 404);
}

/// Called by the one test of the routes, on the database of the program.
pub(crate) fn every_registration_change_read_and_deletion_is_in_the_ledger() {
    let folder = wbs_log::test_folder().unwrap().join("trail");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    a_registration_is_written_once(&folder);
    a_change_and_a_read_are_written();
    a_deletion_is_declared_by_a_person(&folder);
    let verification = ledger().chain.verify(&[]).unwrap();
    assert!(verification.intact && verification.entries > 15, "{verification:?}");
    // Every kind of entry that the catalogue writes is in the chain.
    let kinds: std::collections::BTreeSet<String> = ledger().chain.read(None, usize::MAX, |_| true).unwrap().lines.iter().filter_map(|line| line.entry["event"].as_str().map(String::from)).collect();
    for kind in ["made", "sealed", "copied", "exported", "accessed", "changed", "deleted"] {
        assert!(kinds.contains(kind), "{kind} is not in the ledger: {kinds:?}");
    }
}
