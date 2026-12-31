// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test of the route /api/catalogue/terms, on the made-up scheme files of utils/controlled-vocabularies/tests/schemes.
//! The lists of the EBU (European Broadcasting Union) are not in this repository.

use crate::tests::{act, get_at, ASSET};
use serde_json::{json, Value};
use std::path::Path;

const PATH: &str = "/api/catalogue/terms";
const GENRES: &str = "https://www.ebu.ch/metadata/cs/ebu_TestGenreCS.xml";

fn add_genre(label: &str, identifier: &str) -> (u16, Value) {
    act(json!({"action": "add", "uuid": ASSET, "data_type": "types", "value": {"kind": "genre", "term": {"label": label, "link": format!("{GENRES}#{identifier}")}}}))
}

/// The test of this route. tests.rs calls it, because all tests share the one database of the program, and the lists are one
/// value for the whole program.
pub fn check() {
    // No folder is named: the route says so, and a genre is a link and a label that nobody compared with a list.
    let (status, about) = get_at(PATH, "");
    assert_eq!((status, &about["lists"], &about["schemes"]), (200, &json!(false), &json!([])), "{about}");
    assert!(about["help"].as_str().unwrap().contains("WBS_EBU_SCHEMES"));
    assert_eq!(get_at(PATH, "scheme=TestGenreCS").1["terms"], json!([]));
    assert_eq!(get_at(PATH, &format!("link={GENRES}%232&label=Music")).1, json!({"checked": "not checked against a list", "label": null}));
    let (status, asset) = add_genre("No such genre", "99");
    assert_eq!(status, 200, "{asset}");
    let entry = asset["entries"]["types"].as_array().unwrap().last().unwrap()["entry_id"].clone();
    let report = get_at(PATH, &format!("uuid={ASSET}")).1;
    assert_eq!((&report["lists"], &report["terms"].as_array().unwrap().last().unwrap()["checked"]), (&json!(false), &json!("not checked against a list")), "{report}");
    assert_eq!(act(json!({"action": "remove", "uuid": ASSET, "entry_id": entry})).0, 200);

    // The folders are named: the made-up schemes, and one of our own beside a file that is refused.
    let own = wbs_log::test_folder().unwrap().join("local-schemes");
    std::fs::create_dir_all(&own).unwrap();
    let roles = json!({"name": "StudioRole", "namespace": "https://example.org/vocabularies/", "description": "Jobs that no other list has", "terms": [{"identifier": "1", "labels": {"en": "Tape operator"}}]});
    std::fs::write(own.join("studio-role.json"), roles.to_string()).unwrap();
    std::fs::write(own.join("wrong.json"), "{").unwrap();
    super::load_from(Some(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../utils/controlled-vocabularies/tests/schemes"))), Some(&own));
    let about = get_at(PATH, "").1;
    let names: Vec<&str> = about["schemes"].as_array().unwrap().iter().map(|scheme| scheme["name"].as_str().unwrap()).collect();
    assert_eq!((names, &about["schemes"][2]["local"], &about["help"]), (vec!["TestGenreCS", "TestRoleCS", "local:StudioRole"], &json!(true), &Value::Null), "{about}");
    assert!(about["remarks"].as_array().unwrap().iter().any(|remark| remark["file"] == "ebu_TestEntityCS.xml"), "{about}");

    // The picker: a scheme in its order, and a search. What it gives is ready as the term of a genre.
    let picked = get_at(PATH, "scheme=TestGenreCS&language=fr").1;
    let labels: Vec<&str> = picked["terms"].as_array().unwrap().iter().map(|term| term["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["Parole", "Annonce de station", "Test tone announcement", "Musique", "Line-up music", "Music of the room"]);
    assert_eq!(get_at(PATH, "scheme=TestGenreCS&retired=1&limit=4").1["terms"][3]["retired"], true);
    let found = get_at(PATH, "search=music&scheme=TestGenreCS").1;
    assert_eq!(found["terms"][0], json!({"scheme": "TestGenreCS", "identifier": "2", "label": "Music", "language": "en", "link": format!("{GENRES}#2"), "retired": false, "depth": 0, "value": {"label": "Music", "link": format!("{GENRES}#2")}}));
    assert_eq!(get_at(PATH, "search=tape").1["terms"][0]["scheme"], "local:StudioRole");
    assert_eq!((get_at(PATH, "scheme=NoSuchCS").0, get_at(PATH, "scheme=TestGenreCS&limit=many").0), (404, 400));

    // The done-when of #177: a genre is picked from the scheme, not typed.
    let (status, refused) = add_genre("No such genre", "99");
    assert!(status == 400 && refused["error"].as_str().unwrap().contains("is not in its list"), "{refused}");
    let (status, refused) = add_genre("Noise", "2");
    assert!(status == 400 && refused["error"].as_str().unwrap().contains("has the label \"Music\" in its list"), "{refused}");
    let (status, asset) = act(json!({"action": "add", "uuid": ASSET, "data_type": "types", "value": {"kind": "genre", "term": found["terms"][0]["value"]}}));
    assert_eq!(status, 200, "{asset}");
    assert_eq!(get_at(PATH, &format!("link={GENRES}%232&label=Noise")).1, json!({"checked": "in its list under another label", "label": "Music"}));
    let report = get_at(PATH, &format!("uuid={ASSET}")).1;
    assert_eq!((&report["lists"], report["terms"].as_array().unwrap().last().unwrap()), (&json!(true), &json!({"data_type": "types", "entry_id": asset["entries"]["types"].as_array().unwrap().last().unwrap()["entry_id"], "field": "term", "label": "Music", "link": format!("{GENRES}#2"), "checked": "in its list"})), "{report}");
    assert_eq!(get_at(PATH, "uuid=x").0, 400);
    super::load_from(None, None);
    let _ = std::fs::remove_dir_all(&own);
}
